use std::{
  fs::Metadata,
  io::{Read, Write},
  path::{Path, PathBuf},
};

use compote::{Compote, Env, Toml};
use getset::Getters;
use mako_model::ItemId;
use serde::de::{DeserializeOwned, IntoDeserializer};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use crate::{Error, Host, Layout, Panel, Settings, Themes, env, theme};

/// How many bytes the settings can have. An import has 16 MB at most, and this leaves room for what stays here.
const LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Getters)]
pub struct File {
  #[getset(get = "pub")]
  path: PathBuf,
}

impl File {
  /// Whether a variable such as `MAKO_CLOCK` sets this key, so that Mako cannot change it.
  pub fn is_set_outside(key: &str) -> bool {
    std::env::var_os(format!("MAKO_{}", key.to_uppercase())).is_some()
  }

  pub fn new(path: Option<PathBuf>) -> Result<Self, Error> {
    let path = match path.or_else(|| env::CONFIG_PATH.value().ok()) {
      Some(path) => std::path::absolute(path)?,
      None => dir_spec::config_home()
        .ok_or(Error::XdgDirNotFound("config"))?
        .join("mako/config.toml"),
    };
    Ok(Self {
      path,
    })
  }

  pub fn load(&self) -> Result<Settings, Error> {
    // Without this, a pipe in its place would hold up Mako. The read below tells of any other error.
    if let Ok(metadata) = std::fs::metadata(&self.path) {
      check(&metadata)?;
    }
    let settings: Settings = Compote::from(Toml::path(&self.path))
      .merge(Env::prefixed("MAKO_").split("__").ignore(env::COMPOTE_IGNORE))
      .extract()?;
    settings.validate()?;
    Ok(settings.with_colors().with_marks().with_sizes())
  }

  pub fn save(&self, before: &Settings, after: &Settings) -> Result<(), Error> {
    after.validate()?;
    let source = match read_source(&self.path) {
      Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
      source => source?,
    };
    let mut document: DocumentMut = source.parse()?;
    let old = toml_edit::ser::to_document(before)?;
    let new = toml_edit::ser::to_document(after)?;
    let is_outside = |key: &str| {
      let holds_graphs = key == "graph_sizes" && ["graphs", "overview"].into_iter().any(Self::is_set_outside);
      holds_graphs || Self::is_set_outside(key)
    };
    let (rows, sizes) = (before.overview().rows(), before.overview().sizes());
    if after.overview().rows() == rows && after.overview().sizes() != sizes && !is_outside("graph_sizes") {
      let saved = document.get("graphs").or_else(|| document.get("overview"));
      // Both layouts that a file without rows can stand for.
      let is_first = || {
        [Layout::default(), Layout::in_one_box()]
          .iter()
          .any(|first| first.rows() == rows)
      };
      if !saved.map_or_else(is_first, |saved| {
        read::<Layout>(saved).is_some_and(|saved| saved.rows() == rows)
      }) {
        return Err(moved_meanwhile());
      }
    }
    // A key saved now would count as an old one at the next start, if the marks stayed damaged.
    let has_lost_marks = document.get("waiting").is_some_and(has_lost_marks);
    for (key, item) in new.iter() {
      let is_same = old.get(key).map(ToString::to_string) == Some(item.to_string());
      if key == "hosts" || is_same && !(key == "waiting" && has_lost_marks) || is_outside(key) {
        continue;
      }
      let Ok(mut value) = item.clone().into_value() else {
        continue;
      };
      if let Some(existing) = document.get(key).and_then(Item::as_value) {
        *value.decor_mut() = existing.decor().clone();
      }
      document[key] = Item::Value(value);
    }
    for (key, _) in old.iter() {
      if key != "hosts" && !new.contains_key(key) && !is_outside(key) {
        if matches!(key, "theme_dark" | "theme_light")
          && let Some(current) = document.get(key)
          && current.as_str() != old[key].as_str()
        {
          return Err(Error::Invalid("Another program changed the theme choice.".into()));
        }
        document.remove(key);
      }
    }
    save_hosts(&mut document, before.hosts(), after.hosts())?;
    let text = document.to_string();
    check_size(text.len() as u64)?;
    write(&self.path, &text)
  }

  /// The folder with the themes, beside this file.
  pub fn themes(&self) -> Themes {
    Themes::new(self.path.with_file_name("themes"))
  }
}

/// Writes what changed between two versions of a host, and leaves the rest of its table as the user wrote it. A part
/// with several values goes on one line, so that it stays with its host.
///
/// What is the same in both and not in the table was removed there meanwhile, or is a default, so it stays out. Only the
/// color goes in, since Mako gives one by the place in the list, and the place can change.
fn changed(mut table: Table, old: &Table, new: &Table) -> Table {
  let text = |table: &Table, key: &str| table.get(key).map(ToString::to_string);
  for (key, item) in new {
    if text(old, key) == text(new, key) && (key != "color" || table.contains_key(key)) {
      continue;
    }
    let Ok(mut value) = item.clone().into_value() else {
      continue;
    };
    if let Some(existing) = table.get(key).and_then(Item::as_value) {
      *value.decor_mut() = existing.decor().clone();
    }
    table[key] = Item::Value(value);
  }
  for (key, _) in old {
    if !new.contains_key(key) {
      table.remove(key);
    }
  }
  table
}

fn check(metadata: &Metadata) -> Result<(), Error> {
  if !metadata.is_file() {
    return Err(Error::Invalid("the settings are not in a regular file".into()));
  }
  check_size(metadata.len())
}

fn check_size(size: u64) -> Result<(), Error> {
  if size > LIMIT {
    return Err(Error::Invalid("the settings are larger than 32 MB".into()));
  }
  Ok(())
}

/// Whether nobody can read which hosts wait for a key.
fn has_lost_marks(waiting: &Item) -> bool {
  !waiting.is_table_like()
    || waiting
      .get("keys")
      .is_some_and(|keys| read::<Vec<ItemId>>(keys).is_none())
}

fn is_named(table: &Table, host: &Host) -> bool {
  table.get("name").and_then(Item::as_str) == Some(host.name())
}

/// The error for a size whose rows are gone from the file.
fn moved_meanwhile() -> Error {
  Error::Invalid("another Mako moved these graphs. Open Mako again to see where they are".into())
}

fn read<T: DeserializeOwned>(item: &Item) -> Option<T> {
  T::deserialize(item.clone().into_value().ok()?.into_deserializer()).ok()
}

fn read_source(path: &Path) -> Result<String, Error> {
  // It looks twice, since another file can take the place meanwhile.
  check(&std::fs::metadata(path)?)?;
  let file = theme::open(path)?;
  check(&file.metadata()?)?;
  let mut source = String::new();
  file.take(LIMIT + 1).read_to_string(&mut source)?;
  check_size(source.len() as u64)?;
  Ok(source)
}

fn rows(layout: &Option<Layout<Panel>>) -> Option<&[Vec<Vec<Panel>>]> {
  layout.as_ref().map(Layout::rows)
}

fn save_hosts(document: &mut DocumentMut, before: &[Host], after: &[Host]) -> Result<(), Error> {
  if before == after {
    return Ok(());
  }
  let hosts = document
    .entry("hosts")
    .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
    .as_array_of_tables_mut()
    .ok_or_else(|| Error::Invalid("the config file must list hosts as [[hosts]] tables".into()))?;
  let mut tables: Vec<Table> = std::mem::take(hosts).into_iter().collect();
  let mut saved = Vec::new();
  for (index, host) in after.iter().enumerate() {
    let old = before.iter().find(|old| old.name() == host.name()).or_else(|| {
      // A host with a new name keeps its place, and its old name is gone from the list.
      before
        .get(index)
        .filter(|old| before.len() == after.len() && after.iter().all(|host| host.name() != old.name()))
    });
    if old.is_none_or(|old| old.name() != host.name()) && tables.iter().any(|table| is_named(table, host)) {
      return Err(Error::Invalid(format!(
        "There is already a host named {}.",
        host.name()
      )));
    }
    let new = toml_edit::ser::to_document(host)?;
    saved.push(match old {
      Some(old) => {
        let at = tables.iter().position(|table| is_named(table, old)).ok_or_else(|| {
          Error::Invalid(format!(
            "{} is gone from the settings file, or has another name there, so Mako changed nothing. Open Mako again to \
             read the file.",
            old.name()
          ))
        })?;
        let layout = tables[at].get("layout").and_then(read).and_then(Layout::from_names);
        if !host.sizes.is_empty()
          && host.sizes != old.sizes
          && (old.layout().is_none() || rows(old.layout()) == rows(host.layout()))
          && rows(&layout) != rows(old.layout())
        {
          return Err(moved_meanwhile());
        }
        changed(
          tables.remove(at),
          toml_edit::ser::to_document(old)?.as_table(),
          new.as_table(),
        )
      }
      None => changed(Table::new(), &Table::new(), new.as_table()),
    });
  }
  tables.retain(|table| !before.iter().any(|host| is_named(table, host)));
  for mut table in saved.into_iter().chain(tables) {
    table.set_position(None);
    hosts.push(table);
  }
  Ok(())
}

fn write(path: &Path, contents: &str) -> Result<(), Error> {
  let parent = path.parent().unwrap_or(Path::new("."));
  std::fs::create_dir_all(parent)?;
  let mut file = tempfile::NamedTempFile::new_in(parent)?;
  file.write_all(contents.as_bytes())?;
  mako_files::sync(file.as_file())?;
  file.persist(path)?;
  Ok(())
}

#[cfg(test)]
pub mod tests {
  use mako_model::{ApprovalId, Bytes, KnownAgent};

  use super::*;
  use crate::{Gem, LeftApproval, SourceType};

  pub mod file {
    use std::{process::Command, sync::LazyLock};

    use super::*;

    /// Starts this test program again without the settings that the shell gave it, and ends with the same code. A test
    /// that starts another one with settings of its own marks it with a variable that starts with `MARK`.
    pub static CLEAN: LazyLock<()> = LazyLock::new(|| {
      let is_marked = |name: &std::ffi::OsString| name.to_string_lossy().starts_with(MARK);
      let inherited = inherited();
      if inherited.is_empty() || inherited.iter().any(is_marked) {
        return;
      }
      let status = program().args(std::env::args_os().skip(1)).status().unwrap();
      std::process::exit(status.code().unwrap_or(1));
    });
    const HOSTS: &str = "[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'agent'\n# pi\n\n\
                         [[hosts]]\nname = 'box'\naddress = 'box.lan'\nsource = 'agent'\n# box\n\n\
                         [[hosts]]\nname = 'nas'\naddress = 'nas.lan'\nsource = 'truenas'\n# nas\n";
    const MARK: &str = "MAKO_TEST_";

    /// This test program, without the settings of this one.
    pub fn program() -> Command {
      let mut program = Command::new(std::env::current_exe().unwrap());
      inherited().iter().for_each(|name| {
        program.env_remove(name);
      });
      program
    }

    fn file(source: &str) -> (tempfile::TempDir, File) {
      LazyLock::force(&CLEAN);
      let directory = tempfile::tempdir().unwrap();
      let path = directory.path().join("nested/config.toml");
      if !source.is_empty() {
        write(&path, source).unwrap();
      }
      (directory, File::new(Some(path)).unwrap())
    }

    /// The names of the variables that set something in Mako.
    fn inherited() -> Vec<std::ffi::OsString> {
      let names = std::env::vars_os().map(|(name, _)| name);
      names
        .filter(|name| name.to_string_lossy().to_uppercase().starts_with("MAKO_"))
        .collect()
    }

    fn known() -> KnownAgent {
      KnownAgent {
        certificate: Bytes::random().unwrap(),
        id: ApprovalId::random().unwrap(),
        key: Bytes::random().unwrap(),
      }
    }

    fn left(address: &str, id: ApprovalId) -> LeftApproval {
      LeftApproval {
        address: address.into(),
        certificate: None,
        host: "pi".into(),
        id,
        key: None,
        why: crate::LeftReason::Asked,
      }
    }

    mod load {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_a_damaged_approval_as_none() {
        let good = "{ certificate = 'CC', id = '3fa9c21e', key = 'CC' }".replace("CC", &"ab".repeat(32));
        let approval = |settings: &Settings, host: usize| settings.hosts()[host].approval().map(|known| known.id);
        let id = "3fa9c21e".parse().unwrap();
        let bad = [
          "'yes'".to_owned(),
          "{ id = '3fa9c21e' }".into(),
          good.replacen("ab", "xx", 1),
          good.replace("3fa9c21e", "3FA9"),
          format!("[{good}]"),
        ];
        for bad in bad {
          // The one on the NAS is sound and counts for nothing, since no agent is there.
          let source = HOSTS
            .replace("# pi", &format!("approval = {good}"))
            .replace("# box", &format!("approval = {bad}"))
            .replace("# nas", &format!("approval = {good}"));
          let settings = file(&source).1.load().unwrap();
          assert_eq!(settings.hosts().len(), 3);
          assert_eq!([0, 1, 2].map(|host| approval(&settings, host)), [Some(id), None, None]);
        }
      }

      #[test]
      fn it_counts_a_damaged_panel_layout_as_none() {
        let source = format!("panel_order = ['gpu', 'cpu']\n{HOSTS}panels = ['tasks']\n");
        let (_dir, clean) = file(&source);
        let expected = clean.load().unwrap();
        for bad in [
          "4",
          "['cpu']",
          "[[['cpu'], ['cpu']]]",
          "[[[]]]",
          "[[['cpu'], ['gpu'], ['memory'], ['tasks']]]",
        ] {
          let (_dir, damaged) = file(&format!("{source}layout = {bad}\n"));
          assert_eq!(damaged.load().unwrap(), expected);
        }
      }

      #[test]
      fn it_counts_a_theme_that_is_no_name_as_absent() {
        for value in ["3", "true", "['nord']", "{ name = 'nord' }", "''"] {
          let source = format!("theme_dark = {value} # mine\ntheme_light = 'nord'\n{HOSTS}");
          let (_directory, file) = file(&source);
          let settings = file.load().unwrap();
          assert_eq!((settings.theme(true), settings.theme(false)), ("mako-dark", "nord"));
          assert_eq!(settings.hosts().len(), 3);
          file
            .save(&settings, &settings.clone().with_redraw(crate::Redraw::TWO))
            .unwrap();
          let saved = std::fs::read_to_string(file.path()).unwrap();
          assert!(saved.contains(&format!("theme_dark = {value} # mine")), "{saved}");
        }
      }

      #[test]
      fn it_keeps_a_left_approval_whose_reason_a_later_version_wrote() {
        let list = "left_approvals = [{ address = 'pi.lan', host = 'pi', id = '3fa9c21e', why = 'moved' }]";
        let settings = file(list).1.load().unwrap();
        let why = settings.left_approvals()[0].why;
        assert!(why == crate::LeftReason::Unknown && !why.is_certain());
      }

      #[test]
      fn it_keeps_bad_appearance_settings_until_a_new_choice() {
        let source = "orb = 'red'\narea_overlay = 'red'\nfont = 3\ngraph_titles = 'red'\npixel_titles = 'yes'\ntext_size = '200%'\n";
        let (_dir, file) = file(source);
        let settings = file.load().unwrap();
        assert_eq!(settings, Settings::default());
        let changed = settings.clone().with_redraw(crate::Redraw::TWO);
        file.save(&settings, &changed).unwrap();
        assert!(std::fs::read_to_string(file.path()).unwrap().starts_with(source));
        let picked = changed
          .clone()
          .with_font(Some("Lab Mono".into()))
          .with_area_overlay(false)
          .with_graph_titles(false)
          .with_orb(Some(crate::Gem::Custom(0x12_34_56)))
          .with_text_size(crate::TextSize::Largest);
        file.save(&changed, &picked).unwrap();
        assert_eq!(file.load().unwrap(), picked);
      }

      #[test]
      fn it_keeps_the_settings_of_the_old_look_and_takes_none() {
        let source = "font = \"VT323\"\npixel_titles = false\n";
        let (_dir, file) = file(source);
        let settings = file.load().unwrap();
        assert_eq!(settings, Settings::default());
        file
          .save(&settings, &settings.clone().with_redraw(crate::Redraw::TWO))
          .unwrap();
        assert!(std::fs::read_to_string(file.path()).unwrap().starts_with(source));
      }

      #[test]
      fn it_leaves_out_what_is_damaged_in_the_list_of_left_approvals() {
        let good = "{ address = 'pi.lan', host = 'pi', id = '3fa9c21e', why = 'asked' }";
        for (list, expected) in [
          (format!("[{good}, 7, {{ id = '3fa9c21e' }}]"), 1),
          (
            format!("[{}]", good.replace("host =", "certificate = 'bad', key = 7, host =")),
            1,
          ),
          ("'none'".into(), 0),
          ("[]".into(), 0),
        ] {
          let settings = file(&format!("left_approvals = {list}\n{HOSTS}")).1.load().unwrap();
          assert_eq!(
            settings.left_approvals(),
            vec![left("pi.lan", "3fa9c21e".parse().unwrap()); expected]
          );
          assert_eq!(settings.hosts().len(), 3);
        }
      }

      #[test]
      fn it_marks_every_host_when_nobody_can_read_the_marks() {
        let load = |waiting: &str| file(&format!("{waiting}\n{HOSTS}")).1.load().unwrap();
        let clean = load("");
        assert!(clean.waiting().is_empty());
        let all: Vec<_> = clean.hosts().iter().map(Host::id).collect();
        let one = format!("['{}']", all[2]);
        for (waiting, marked, outside) in [
          (format!("{{ keys = {one}, outside = true }}"), &all[2..], true),
          (
            format!("{{ destinations = ['bad'], keys = {one}, outside = true }}"),
            &all[2..],
            true,
          ),
          (
            format!("{{ approvals = 4, keys = {one}, outside = 'bad' }}"),
            &all[2..],
            false,
          ),
          ("{ outside = true }".into(), &all[..0], true),
          ("{ keys = ['bad'], outside = true }".into(), &all[..], true),
          ("{ keys = 'bad' }".into(), &all[..], false),
          ("'bad'".into(), &all[..], false),
          ("[]".into(), &all[..], false),
        ] {
          let settings = load(&format!("waiting = {waiting}"));
          assert_eq!(settings.waiting().keys, marked, "{waiting}");
          assert_eq!(settings.waiting().outside, outside, "{waiting}");
          assert_eq!(settings.hosts(), clean.hosts());
        }
      }

      #[test]
      fn it_reads_a_clock_with_a_code_of_an_older_version() {
        for (old, new) in [("%v", "%e-%b-%Y"), ("%+", "%Y-%m-%dT%H:%M:%S%.f%:z")] {
          let (_directory, file) = file(&format!("clock = '{old}'\n"));
          assert_eq!(file.load().unwrap().clock().to_string(), new);
        }
      }

      #[test]
      fn it_reads_the_redraw_time_from_a_variable() {
        if std::env::var_os("MAKO_TEST_REDRAW").is_none() {
          let name = std::thread::current().name().unwrap().to_owned();
          for text in ["300ms", "250ms"] {
            let child = program()
              .args(["--exact", &name])
              .env("MAKO_TEST_REDRAW", "1")
              .env("MAKO_REDRAW", text)
              .output()
              .unwrap();
            let said = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && said.contains("1 passed"), "{said}");
          }
          return;
        }
        let (_directory, file) = file("redraw = '5s'");
        if std::env::var("MAKO_REDRAW").unwrap() == "300ms" {
          assert_eq!(file.load().unwrap().redraw().to_string(), "300ms");
        } else {
          assert!(
            file
              .load()
              .unwrap_err()
              .to_string()
              .contains("250ms is not a redraw time.")
          );
        }
      }

      #[test]
      fn it_reads_the_settings_of_26_12_1_with_its_presets() {
        let (_directory, file) = file(
          "redraw = '5s'\npreset = 'Preset 1'\npresets = [{ name = 'Preset 1', panels = ['cpu'] }]\n\n\
           [[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\ninterface = 'eth0'\n",
        );
        let settings = file.load().unwrap();
        let host = &settings.hosts()[0];
        assert_eq!(settings.redraw(), crate::Redraw::FIVE);
        assert_eq!(
          (host.name().as_str(), host.interface().as_deref()),
          ("pi", Some("eth0"))
        );
        assert_eq!(host.panels(), None);
        file
          .save(&settings, &settings.clone().with_redraw(crate::Redraw::TWO))
          .unwrap();
        assert_eq!(file.load().unwrap(), settings.with_redraw(crate::Redraw::TWO));
      }

      #[test]
      fn it_reads_the_themes_from_variables_and_never_saves_them() {
        const CHILD: &str = "MAKO_TEST_THEMES";
        if std::env::var_os(CHILD).is_none() {
          // Variables count for the whole process, so this test runs once more in one of its own.
          let name = std::thread::current().name().unwrap().to_owned();
          let child = program()
            .args(["--exact", &name])
            .env(CHILD, "1")
            .env("MAKO_THEME_DARK", "coal")
            .env("MAKO_THEME_LIGHT", "chalk")
            .output()
            .unwrap();
          let said = String::from_utf8_lossy(&child.stdout);
          assert!(child.status.success() && said.contains("1 passed"), "{said}");
          return;
        }
        let (_directory, file) = file("theme_dark = 'nord'\n");
        let settings = file.load().unwrap();
        assert_eq!((settings.theme(true), settings.theme(false)), ("coal", "chalk"));
        let changed = settings
          .clone()
          .with_redraw(crate::Redraw::TWO)
          .with_theme_dark(Some("amber".into()))
          .with_theme_light(None);
        file.save(&settings, &changed).unwrap();
        assert_eq!(
          std::fs::read_to_string(file.path()).unwrap(),
          "theme_dark = 'nord'\nredraw = \"2s\"\n"
        );
      }

      #[test]
      fn it_refuses_a_redraw_time_outside_the_steps() {
        for text in ["0ms", "50ms", "250ms", "10.1s", "-1s", "1", "fast", ""] {
          let (_directory, file) = file(&format!("redraw = '{text}'"));
          let error = file.load().unwrap_err().to_string();
          assert!(
            error.contains(&format!(
              "{text} is not a redraw time. Use 100ms to 10s in steps of 100ms, such as 300ms or 1.5s."
            )),
            "{error}"
          );
        }
      }

      #[test]
      fn it_refuses_two_hosts_with_one_name() {
        let host = "[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\n";
        assert!(file(&host.repeat(2)).1.load().is_err());
      }

      #[test]
      fn it_starts_without_a_file() {
        assert!(file("").1.load().unwrap().hosts().is_empty());
      }
    }

    mod save {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_a_host_only_when_the_file_has_none_of_its_name() {
        let (_directory, file) = file(HOSTS);
        let before = file.load().unwrap();
        // Somebody adds one by hand meanwhile.
        let edited = format!("{HOSTS}\n[[hosts]]\nname = 'attic'\naddress = 'attic.lan'\nsource = 'ssh'\n");
        std::fs::write(file.path(), &edited).unwrap();
        let with = |name| {
          let host = Host::new(name, "10.0.0.7", SourceType::Ssh).unwrap();
          before.clone().with_host(host).unwrap()
        };
        let error = file.save(&before, &with("attic")).unwrap_err();
        assert!(matches!(error, Error::Invalid(_)), "{error}");
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), edited);
        file.save(&before, &with("shed")).unwrap();
        let settings = file.load().unwrap();
        let names: Vec<_> = settings.hosts().iter().map(Host::name).collect();
        assert_eq!(names, ["pi", "box", "nas", "shed", "attic"]);
      }

      #[test]
      fn it_adds_and_clears_the_docs_folder() {
        let (_directory, file) = file("clock = '12h' # mine\n");
        let before = file.load().unwrap();
        assert_eq!(before.docs(), &None);
        let picked = before.with_docs(Some("/srv/docs of the lab".into()));
        file.save(&file.load().unwrap(), &picked).unwrap();
        assert_eq!(file.load().unwrap(), picked);
        file.save(&picked, &picked.clone().with_docs(None)).unwrap();
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "clock = '12h' # mine\n");
      }

      #[test]
      fn it_adds_and_clears_the_links_out_of_the_docs_folder() {
        let (_directory, file) = file("clock = '12h' # mine\n");
        let before = file.load().unwrap();
        let linked = before.clone().with_docs_links(vec!["/srv/notes.md".into()]);
        file.save(&before, &linked).unwrap();
        assert_eq!(file.load().unwrap(), linked);
        file.save(&linked, &before).unwrap();
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "clock = '12h' # mine\n");
      }

      #[test]
      fn it_adds_and_clears_the_owner_of_a_key() {
        let source = "[[hosts]]\nname = 'nas' # shelf\naddress = 'nas.lan'\nsource = 'truenas'\ncolor = 'gold'\n\n# small\n\
                      [[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\n";
        let (_directory, file) = file(source);
        let before = file.load().unwrap();
        assert_eq!(before.hosts()[0].key_owner(), &None);
        let nas = before.hosts()[0]
          .clone()
          .with_key_name(Some("mako".into()))
          .with_key_owner(Some("sam".into()));
        let owned = before.clone().with_changed_host("nas", nas).unwrap();
        file.save(&before, &owned).unwrap();
        assert_eq!(file.load().unwrap(), owned);
        let saved = std::fs::read_to_string(file.path()).unwrap();
        for kept in ["'nas' # shelf", "# small", "key_owner = \"sam\"", "key_name = \"mako\""] {
          assert!(saved.contains(kept), "{saved}");
        }
        file.save(&owned, &owned.clone().without_key_owner("nas")).unwrap();
        let saved = std::fs::read_to_string(file.path()).unwrap();
        assert!(!saved.contains("key_"), "{saved}");
      }

      #[test]
      fn it_adds_and_clears_the_themes() {
        let (_directory, file) = file("clock = '12h' # mine\n");
        let before = file.load().unwrap();
        assert_eq!((before.theme(true), before.theme(false)), ("mako-dark", "mako-light"));
        // A name that leads elsewhere is only that of a theme that is gone, so it stops nothing.
        let picked = before
          .clone()
          .with_theme_dark(Some("../nord".into()))
          .with_theme_light(Some("chalk".into()));
        file.save(&before, &picked).unwrap();
        assert_eq!(file.load().unwrap(), picked);
        let cleared = picked.clone().with_theme_dark(None).with_theme_light(None);
        file.save(&picked, &cleared).unwrap();
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "clock = '12h' # mine\n");
      }

      #[test]
      fn it_adds_and_removes_hosts_without_touching_the_others() {
        let (_directory, file) =
          file("# mine\n[[hosts]]\nname = 'pi' # shelf\naddress = 'pi.lan'\nsource = 'ssh'\nextra = 1\n");
        let before = file.load().unwrap();
        let nas = Host::new("nas", "nas.lan", SourceType::TrueNas)
          .unwrap()
          .with_description("Pools".into());
        let after = before.clone().with_host(nas).unwrap();
        file.save(&before, &after).unwrap();
        assert_eq!(file.load().unwrap(), after);
        let source = std::fs::read_to_string(file.path()).unwrap();
        assert!(source.contains("name = 'pi' # shelf") && source.contains("extra = 1"));
        file.save(&after, &after.clone().without_host("pi")).unwrap();
        let left = file.load().unwrap();
        assert_eq!(left.hosts().len(), 1);
        assert_eq!(left.hosts()[0].name(), "nas");
      }

      #[test]
      fn it_changes_only_what_changed_and_keeps_comments() {
        let (_directory, file) = file("# keep\nredraw = \"5s\" # slow\nunknown = 1\n");
        let before = file.load().unwrap();
        file
          .save(&before, &before.clone().with_redraw(crate::Redraw::TWO))
          .unwrap();
        assert_eq!(
          std::fs::read_to_string(file.path()).unwrap(),
          "# keep\nredraw = \"2s\" # slow\nunknown = 1\n"
        );
      }

      #[test]
      fn it_writes_the_area_overlay_as_one_line_that_an_older_mako_skips() {
        // `later` stands for a key that this Mako does not know, as an older one does not know `area_overlay`.
        let (_directory, file) = file("later = false\n");
        let before = file.load().unwrap();
        assert_eq!(before, Settings::default());
        let after = before.clone().with_area_overlay(false);
        file.save(&before, &after).unwrap();
        assert_eq!(
          std::fs::read_to_string(file.path()).unwrap(),
          "later = false\narea_overlay = false\n"
        );
        assert_eq!(file.load().unwrap(), after);
      }

      #[test]
      fn it_smooths_graphs_and_ignores_the_style_of_an_older_mako() {
        let (_directory, file) = file("graph_style = '16-bit' # old\n");
        let before = file.load().unwrap();
        assert_eq!(before, Settings::default());
        assert_eq!(before.graph_smoothing(), crate::GraphSmoothing::Medium);
        let after = before.clone().with_graph_smoothing(crate::GraphSmoothing::Off);
        file.save(&before, &after).unwrap();
        assert_eq!(
          std::fs::read_to_string(file.path()).unwrap(),
          "graph_style = '16-bit' # old\ngraph_smoothing = \"off\"\n"
        );
        assert_eq!(file.load().unwrap(), after);
      }

      #[test]
      fn it_drops_an_approval_with_its_host_or_its_source() {
        let (_directory, file) = file(HOSTS);
        let before = file.load().unwrap();
        let ssh = Host::new("pi", "pi.lan", SourceType::Ssh).unwrap();
        let approved = before
          .clone()
          .with_changed_host_by("pi", |host| host.with_approval(Some(known())));
        for after in [
          approved.clone().without_host("pi"),
          approved.clone().without_approval("pi"),
          approved.clone().with_changed_host("pi", ssh.clone()).unwrap(),
        ] {
          file.save(&file.load().unwrap(), &before).unwrap();
          file.save(&before, &approved).unwrap();
          file.save(&approved, &after).unwrap();
          assert_eq!(file.load().unwrap(), after);
          let saved = std::fs::read_to_string(file.path()).unwrap();
          assert!(!saved.contains("approval"), "{saved}");
        }
        // It does not come back with the agent.
        let agent = Host::new("pi", "pi.lan", SourceType::Agent).unwrap();
        let changed = approved.with_changed_host("pi", ssh).unwrap();
        assert!(
          changed.with_changed_host("pi", agent).unwrap().hosts()[0]
            .approval()
            .is_none()
        );
      }

      #[test]
      fn it_edits_and_moves_hosts_and_keeps_their_comments() {
        let (_directory, file) = file(
          "[[hosts]]\nname = 'pi' # shelf\naddress = 'pi.lan'\nsource = 'ssh'\nextra = 1\n\n# big one\n\
           [[hosts]]\nname = 'nas'\naddress = 'nas.lan'\nsource = 'truenas'\n",
        );
        let before = file.load().unwrap();
        let renamed = Host::new("berry", "pi.lan", SourceType::Ssh)
          .unwrap()
          .with_color(Gem::Teal);
        let edited = before.clone().with_changed_host("pi", renamed).unwrap();
        file.save(&before, &edited).unwrap();
        assert_eq!(file.load().unwrap(), edited);
        let moved = edited.clone().with_moved_host("nas", -1);
        file.save(&edited, &moved).unwrap();
        assert_eq!(file.load().unwrap(), moved);
        assert_eq!(moved.hosts()[0].name(), "nas");
        let source = std::fs::read_to_string(file.path()).unwrap();
        assert!(
          source.contains("name = \"berry\" # shelf") && source.contains("extra = 1") && source.contains("# big one"),
          "{source}"
        );
        assert!(source.contains("color = \"gold\""), "{source}");
      }

      /// It is one line in the table of its host. A table of its own would have no place in a file that somebody edits.
      #[test]
      fn it_keeps_an_approval_with_its_host() {
        let (_directory, file) = file(HOSTS);
        let before = file.load().unwrap();
        let known = known();
        let approved = before
          .clone()
          .with_changed_host_by("pi", |host| host.with_approval(Some(known.clone())));
        file.save(&before, &approved).unwrap();
        let saved = std::fs::read_to_string(file.path()).unwrap();
        assert!(
          saved.contains("\napproval = { certificate = \"") && saved.contains("# pi\n"),
          "{saved}"
        );
        assert!(!saved.contains("[hosts."), "{saved}");
        // The form gives a host that knows nothing of an approval.
        let host = Host::new("attic", "10.0.0.7:99", SourceType::Agent)
          .unwrap()
          .with_color(Gem::Lime)
          .with_description("Up there".into());
        let changed = approved.clone().with_changed_host("pi", host).unwrap();
        file.save(&approved, &changed).unwrap();
        let settings = file.load().unwrap();
        assert_eq!(settings, changed);
        assert_eq!(settings.hosts()[0].approval(), Some(&known));
        let new = Host::new("new", "new.lan", SourceType::Agent)
          .unwrap()
          .with_approval(Some(known.clone()));
        let more = settings.clone().with_host(new).unwrap();
        file.save(&settings, &more).unwrap();
        assert_eq!(file.load().unwrap(), more);
        assert_eq!(more.hosts()[3].approval(), Some(&known));
      }

      #[test]
      fn it_keeps_old_and_new_panel_settings_until_the_layout_changes() {
        use crate::Panel::{Cpu, Gpu, Latency, Load, Memory, Network, Storage, Tasks};

        let layout = "layout = [[[ 'gpu', 'new' ]]] # keep";
        for line in ["", layout] {
          let source = format!("panel_order = ['gpu', 'cpu']\n{HOSTS}panels = ['tasks']\nextra = 1 # keep\n{line}\n");
          let (_dir, file) = file(&source);
          let before = file.load().unwrap();
          let host = &before.hosts()[2];
          assert_eq!(before.arranged(&[Cpu, Gpu]), [Gpu, Cpu]);
          assert_eq!(host.panels(), Some(vec![Tasks, Latency, Load]));
          if line.is_empty() {
            assert_eq!(host.layout(), &None);
          } else {
            assert_eq!(
              host.layout().as_ref().unwrap().rows(),
              [
                vec![vec![Gpu]],
                vec![vec![Cpu]],
                vec![vec![Memory]],
                vec![vec![Storage]],
                vec![vec![Network]],
                vec![vec![Latency], vec![Load]],
                vec![vec![Tasks]]
              ]
            );
          }
          let after = before
            .clone()
            .with_changed_host_by("nas", |host| host.with_color(Gem::Pink));
          file.save(&before, &after).unwrap();
          let saved = std::fs::read_to_string(file.path()).unwrap();
          assert!(saved.contains("extra = 1 # keep"));
          assert_eq!(
            saved.lines().find(|line| line.starts_with("layout")),
            (!line.is_empty()).then_some(line)
          );
        }
      }

      #[test]
      fn it_keeps_latency_and_load_out_of_what_an_older_mako_refuses() {
        use crate::Panel::{Cpu, Gpu, Latency, Load, Memory, Network, Storage, Tasks};

        /// How 26.12.4 reads a file. Each name that it does not know in `panels` or `panel_order` is an error.
        #[derive(serde::Deserialize)]
        struct Old {
          hosts: Vec<OldHost>,
          #[serde(default)]
          panel_order: Vec<OldPanel>,
        }

        #[derive(serde::Deserialize)]
        struct OldHost {
          panels: Option<Vec<OldPanel>>,
        }

        #[derive(Debug, PartialEq, serde::Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum OldPanel {
          Cpu,
          Gpu,
          Memory,
          Network,
          Storage,
          Tasks,
        }

        // The file of an older Mako says nothing of the two, so both show.
        let (_directory, file) = file(&format!("{HOSTS}panels = ['cpu', 'tasks']\n"));
        let mut before = file.load().unwrap();
        assert_eq!(before.hosts()[2].panels(), Some(vec![Cpu, Tasks, Latency, Load]));
        for (shown, hidden) in [
          (vec![Cpu, Tasks, Load], Some(r#"hidden_panels = ["latency"]"#)),
          (vec![], Some(r#"hidden_panels = ["latency", "load"]"#)),
          (vec![Gpu, Latency, Load], None),
        ] {
          let after = before
            .clone()
            .with_panel_order(vec![Tasks, Network, Latency, Load, Cpu, Gpu, Memory, Storage])
            .with_changed_host_by("nas", |host| host.with_panels(Some(shown.clone())));
          file.save(&before, &after).unwrap();
          let text = std::fs::read_to_string(file.path()).unwrap();
          assert_eq!(text.lines().find(|line| line.starts_with("hidden_panels")), hidden);
          before = file.load().unwrap();
          assert_eq!(before.hosts(), after.hosts());
          assert_eq!(before.hosts()[2].panels(), Some(shown.clone()));
          assert_eq!(before.arranged(&Panel::ALL), after.arranged(&Panel::ALL));
          let old: Old = Compote::from(Toml::path(file.path())).extract().unwrap();
          assert_eq!(old.panel_order.len(), 6);
          assert_eq!(
            old.hosts[2].panels.as_ref().unwrap().len(),
            shown.iter().filter(|panel| !matches!(panel, Latency | Load)).count()
          );
        }
        // An older Mako leaves the key that it does not know when it changes the other one.
        let source = format!("{HOSTS}hidden_panels = ['load', 'later']\npanels = ['gpu']\n");
        std::fs::write(file.path(), source).unwrap();
        assert_eq!(file.load().unwrap().hosts()[2].panels(), Some(vec![Gpu, Latency]));
      }

      #[test]
      fn it_keeps_the_earlier_overview_after_a_move_and_reset() {
        use mako_model::Metric;

        use crate::Place;

        #[derive(serde::Deserialize)]
        struct Old {
          overview: Layout,
        }

        let old = "overview = [[['cpu'], ['gpu', 'memory', 'disk', 'network', 'load']]] # keep\n";
        let (_directory, file) = file(old);
        let before = file.load().unwrap();
        assert_eq!(before.overview().rows()[0].len(), 2);
        let unchanged = before.clone().with_vim_keys(!before.vim_keys());
        file.save(&before, &unchanged).unwrap();
        assert!(!std::fs::read_to_string(file.path()).unwrap().contains("graphs"));
        assert_eq!(before.overview().rows()[0][1][4], Metric::Latency);
        let layout = before
          .overview()
          .moved(Metric::Latency, Metric::Cpu, Place::Below)
          .unwrap();
        let moved = unchanged.clone().with_overview(layout);
        file.save(&unchanged, &moved).unwrap();
        assert_eq!(file.load().unwrap(), moved);
        let reset = moved.clone().with_overview(Layout::default());
        file.save(&moved, &reset).unwrap();
        assert_eq!(file.load().unwrap(), reset);
        let saved = std::fs::read_to_string(file.path()).unwrap();
        assert!(saved.starts_with(old));
        assert!(saved.contains("graphs"));
        let future = saved.replace("\"gpu\"", "\"future\"");
        assert!(future.contains("future"));
        std::fs::write(file.path(), future).unwrap();
        let legacy: Old = Compote::from(Toml::path(file.path())).extract().unwrap();
        assert_eq!(&legacy.overview, before.overview());
      }

      #[test]
      fn it_keeps_one_box_that_has_only_a_size_in_the_file() {
        use mako_model::Metric;

        let first =
          "graph_sizes = [{ height = 300, row = [['cpu', 'gpu', 'memory', 'disk', 'network', 'latency', 'load']] }]\n";
        let (_directory, file) = file(first);
        let before = file.load().unwrap();
        assert_eq!(before.overview().rows(), [vec![Metric::ALL.to_vec()]]);
        assert_eq!(before.overview().height(0), Some(300));
        // It stays one box with another height, and with the normal one.
        let mut before = before;
        for height in [Some(400), None] {
          let layout = before.overview().clone();
          let after = before
            .clone()
            .with_overview(layout.with_height(0, height.map(|height| height as f32)));
          file.save(&before, &after).unwrap();
          before = file.load().unwrap();
          assert_eq!(before.overview().rows(), [vec![Metric::ALL.to_vec()]]);
          assert_eq!(before.overview().height(0), height);
        }
        let reset = before.clone().with_overview(Layout::default());
        file.save(&before, &reset).unwrap();
        assert_eq!(file.load().unwrap().overview(), &Layout::default());
      }

      #[test]
      fn it_keeps_the_form_of_a_redraw_time() {
        let (_directory, file) = file("redraw = '0.5s' # fast\n");
        let before = file.load().unwrap();
        file
          .save(
            &before,
            &before.clone().with_background_update(!before.background_update()),
          )
          .unwrap();
        assert!(
          std::fs::read_to_string(file.path())
            .unwrap()
            .starts_with("redraw = '0.5s' # fast\n")
        );
      }

      #[test]
      fn it_keeps_the_layout_next_to_hosts() {
        use mako_model::Metric;

        use crate::Place;

        let (_directory, file) = file("[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\n");
        let mut before = file.load().unwrap();
        for _ in 0..2 {
          let layout = before.overview().moved(Metric::Gpu, Metric::Cpu, Place::Below);
          let after = before.clone().with_overview(layout.unwrap_or_default());
          file.save(&before, &after).unwrap();
          assert_eq!(file.load().unwrap(), after);
          before = after;
        }
        let after = before.clone().with_overview(Layout::default());
        file.save(&before, &after).unwrap();
        assert_eq!(file.load().unwrap(), after);
      }

      #[test]
      fn it_keeps_the_rows_that_the_file_has_with_no_sizes() {
        let all = "[[['cpu', 'gpu', 'memory', 'disk', 'network', 'latency', 'load']]]";
        let first = "[[['cpu'], ['memory']], [['gpu'], ['disk'], ['network']], [['latency'], ['load']]]";
        for (key, rows, count) in [
          ("overview", all, 1),
          ("graphs", all, 1),
          ("overview", first, 3),
          ("graphs", first, 3),
        ] {
          let (_directory, file) = file(&format!("{key} = {rows}\n"));
          let settings = file.load().unwrap();
          assert_eq!(settings.overview().rows().len(), count, "{key}");
          assert!(settings.overview().sizes().is_empty(), "{key}");
        }
      }

      #[test]
      fn it_keeps_the_sizes_apart_from_what_older_versions_read() {
        use mako_model::Metric;

        use crate::Place;

        /// How 26.12.4 reads the rows.
        #[derive(serde::Deserialize)]
        struct Old {
          graphs: Option<Vec<Vec<Vec<Metric>>>>,
          hosts: Vec<OldHost>,
          overview: Vec<Vec<Vec<Metric>>>,
        }

        #[derive(serde::Deserialize)]
        struct OldHost {
          layout: Option<Vec<Vec<Vec<String>>>>,
        }

        let old = "overview = [[['cpu', 'gpu'], ['memory', 'disk', 'network', 'latency', 'load']]] # keep\n";
        let source = format!("{old}extra = 1 # mine\n{HOSTS}layout = [[['cpu'], ['gpu', 'new']], [['later']]] # nas\n");
        let (_directory, file) = file(&source);
        let before = file.load().unwrap();
        let sized = before.overview().clone().with_height(0, Some(300.0));
        let sized = before.clone().with_overview(sized.with_shares(0, &[0.64, 0.36]));
        let layout = before.hosts()[2].layout().clone().unwrap().with_height(0, Some(200.0));
        let sized = sized.with_changed_host_by("nas", |host| host.with_layout(Some(layout.clone())));
        file.save(&before, &sized).unwrap();
        let text = std::fs::read_to_string(file.path()).unwrap();
        for kept in [
          old,
          "extra = 1 # mine\n",
          "# box\n",
          "layout = [[['cpu'], ['gpu', 'new']], [['later']]] # nas\n",
          "graph_sizes = [{ height = 300, row = [[\"cpu\", \"gpu\"], ",
          "shares = [0.64, 0.36] }]\n",
        ] {
          assert!(text.contains(kept), "{kept}: {text}");
        }
        assert!(!text.contains("graphs ="), "{text}");
        assert_eq!(file.load().unwrap(), sized);
        let read: Old = Compote::from(Toml::path(file.path())).extract().unwrap();
        assert_eq!(read.overview, before.overview().rows());
        assert!(read.graphs.is_none());
        assert_eq!(
          read.hosts[2].layout.as_ref().unwrap()[0],
          [vec!["cpu"], vec!["gpu", "new"]]
        );
        // Another host gets no size, and a move, a new name and an edit keep them.
        assert!(sized.hosts()[..2].iter().all(|host| host.sizes.is_empty()));
        let renamed = Host::new("rack", "nas.lan", SourceType::TrueNas).unwrap();
        let edited = sized.clone().with_changed_host("nas", renamed).unwrap();
        let edited = edited.with_moved_host("rack", -1);
        file.save(&sized, &edited).unwrap();
        let settings = file.load().unwrap();
        assert_eq!(settings, edited);
        assert_eq!(settings.hosts()[1].layout(), &Some(layout));
        // A move writes the rows with the sizes that are left, and a cleared layout takes them along.
        let moved = settings
          .overview()
          .moved(Metric::Gpu, Metric::Cpu, Place::Below)
          .unwrap();
        let moved = settings.clone().with_overview(moved);
        file.save(&settings, &moved).unwrap();
        assert_eq!(file.load().unwrap(), moved);
        assert_eq!(moved.overview().height(0), Some(300));
        let cleared = moved.clone().with_overview(Layout::in_one_box());
        let cleared = cleared.with_changed_host_by("rack", |host| host.with_layout(None));
        file.save(&moved, &cleared).unwrap();
        assert_eq!(file.load().unwrap(), cleared);
        assert!(!std::fs::read_to_string(file.path()).unwrap().contains("sizes"));
      }

      #[test]
      fn it_keeps_the_sizes_of_two_makos_for_different_hosts() {
        let source = HOSTS.replace("# pi", "layout = [[['cpu'], ['gpu']]]");
        let (_directory, file) = file(&source);
        let before = file.load().unwrap();
        let sized = |name: &str, height| {
          before.clone().with_changed_host_by(name, |host| {
            let layout = host
              .layout()
              .clone()
              .unwrap_or_else(|| Layout::first(&Panel::FIRST, &Panel::ALL));
            host.with_layout(Some(layout.with_height(0, Some(height))))
          })
        };
        file.save(&before, &sized("pi", 200.0)).unwrap();
        file.save(&before, &sized("box", 300.0)).unwrap();
        let settings = file.load().unwrap();
        let height = |host: usize| settings.hosts()[host].layout().as_ref()?.height(0);
        assert_eq!([height(0), height(1), height(2)], [Some(200), Some(300), None]);
      }

      #[test]
      fn it_leaves_out_a_field_that_someone_removed_from_the_file() {
        let source = "[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\ninterface = 'eth0'\n";
        let (_directory, file) = file(source);
        let before = file.load().unwrap();
        std::fs::write(file.path(), source.replace("interface = 'eth0'\n", "")).unwrap();
        let after = before
          .clone()
          .with_changed_host_by("pi", |host| host.with_shows_docs(true));
        file.save(&before, &after).unwrap();
        let settings = file.load().unwrap();
        let host = &settings.hosts()[0];
        assert_eq!((host.interface(), host.shows_docs()), (&None, true));
      }

      #[test]
      fn it_leaves_the_first_layout_out_until_somebody_changes_it() {
        use mako_model::Metric;

        /// How 26.12.4 reads the rows.
        #[derive(serde::Deserialize)]
        struct Old {
          graphs: Vec<Vec<Vec<Metric>>>,
        }

        // What nobody can read counts as nothing.
        for source in ["", HOSTS, "graph_sizes = 'tall'\n", "overview = [[['cpu', 'cpu']]]\n"] {
          let (_directory, file) = file(source);
          let before = file.load().unwrap();
          assert_eq!(before.overview(), &Layout::default(), "{source}");
          let other = before.clone().with_vim_keys(!before.vim_keys());
          file.save(&before, &other).unwrap();
          let text = std::fs::read_to_string(file.path()).unwrap();
          assert!(text.contains(source) && !text.contains("graphs"), "{text}");
          // The rows go along with a size, so that an older Mako and a later one show the same ones.
          let mut before = other;
          for layout in [
            Layout::default().with_height(0, Some(400.0)),
            Layout::default().with_sizes(&[]),
            Layout::default(),
          ] {
            let after = before.clone().with_overview(layout.clone());
            file.save(&before, &after).unwrap();
            before = file.load().unwrap();
            assert_eq!(before.overview(), &layout);
            let old: Old = Compote::from(Toml::path(file.path())).extract().unwrap();
            assert_eq!(old.graphs, layout.rows());
          }
        }
      }

      #[test]
      fn it_refuses_a_file_over_the_limit_and_leaves_it() {
        let (_directory, file) = file(&"#".repeat(LIMIT as usize));
        let settings = file.load().unwrap();
        let changed = settings.clone().with_redraw(crate::Redraw::TWO);
        // The file fits, and the one with the change would not.
        for size in [LIMIT, LIMIT + 1] {
          std::fs::File::options()
            .write(true)
            .open(file.path())
            .unwrap()
            .set_len(size)
            .unwrap();
          let error = file.save(&settings, &changed).unwrap_err();
          assert_eq!(error.to_string(), "the settings are larger than 32 MB");
          assert_eq!(file.path().metadata().unwrap().len(), size);
        }
        assert!(file.load().is_err());
      }

      #[cfg(unix)]
      #[test]
      fn it_refuses_a_pipe_without_waiting() {
        use std::os::unix::fs::FileTypeExt;

        let (_directory, file) = file("vim_keys = false\n");
        let settings = file.load().unwrap();
        std::fs::remove_file(file.path()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(file.path()).status().unwrap();
        assert!(made.success());
        let changed = settings.clone().with_redraw(crate::Redraw::TWO);
        assert!(file.save(&settings, &changed).is_err() && file.load().is_err());
        assert!(file.path().metadata().unwrap().file_type().is_fifo());
      }

      #[test]
      fn it_refuses_a_size_for_rows_that_another_mako_moved() {
        use mako_model::Metric;

        use crate::Place;

        let (_directory, file) = file(HOSTS);
        let before = file.load().unwrap();
        let overview = before.overview().clone().with_height(0, Some(300.0));
        let first = Layout::first(&Panel::FIRST, &Panel::ALL);
        let with_layout = |layout| {
          before
            .clone()
            .with_changed_host_by("pi", |host| host.with_layout(Some(layout)))
        };
        let sized = [
          before.clone().with_overview(overview),
          with_layout(first.clone().with_height(0, Some(300.0))),
        ];
        let split = before.overview().moved(Metric::Gpu, Metric::Cpu, Place::Below);
        let merged = first.moved(Panel::Gpu, Panel::Cpu, Place::Tabs);
        let moved = with_layout(merged.unwrap()).with_overview(split.unwrap());
        file.save(&before, &moved).unwrap();
        let text = std::fs::read_to_string(file.path()).unwrap();
        for sized in sized {
          assert!(file.save(&before, &sized).is_err());
          assert_eq!(std::fs::read_to_string(file.path()).unwrap(), text);
        }
        assert_eq!(file.load().unwrap(), moved);
      }

      #[test]
      fn it_refuses_to_clear_a_theme_that_another_mako_picked() {
        let (_directory, file) = file("theme_dark = 'first'\n");
        let before = file.load().unwrap();
        std::fs::write(&file.path, "theme_dark = 'other'\n").unwrap();
        assert!(file.save(&before, &before.clone().with_theme_dark(None)).is_err());
        assert_eq!(file.load().unwrap().theme(true), "other");
      }

      #[test]
      fn it_refuses_to_write_back_a_host_that_someone_removed_from_the_file() {
        let (_directory, file) = file(HOSTS);
        let before = file.load().unwrap();
        let left = HOSTS.split_once("[[hosts]]\nname = 'box'").unwrap().1;
        let left = format!("[[hosts]]\nname = 'box'{left}");
        std::fs::write(file.path(), &left).unwrap();
        let renamed = Host::new("berry", "pi.lan", SourceType::Agent).unwrap();
        for after in [
          before.clone().with_moved_host("box", 1),
          before.clone().with_changed_host("pi", renamed).unwrap(),
        ] {
          let error = file.save(&before, &after).unwrap_err().to_string();
          assert!(error.starts_with("pi is gone from the settings file"), "{error}");
          assert_eq!(std::fs::read_to_string(file.path()).unwrap(), left);
        }
        // Mako removes it too, so both agree.
        file.save(&before, &before.clone().without_host("pi")).unwrap();
        assert_eq!(file.load().unwrap().hosts().len(), 2);
      }

      #[test]
      fn it_remembers_an_approval_that_a_host_leaves_behind() {
        let (_directory, file) = file(&format!("# mine\nextra = 1\n{HOSTS}"));
        let before = file.load().unwrap();
        let (one, two) = (known().id, known().id);
        let after = before
          .clone()
          .without_host("pi")
          .with_left_approval(left("pi.lan", one))
          .with_left_approval(left("pi.lan", two))
          .with_left_approval(LeftApproval {
            certificate: Some(Bytes::random().unwrap()),
            key: Some(Bytes::random().unwrap()),
            ..left("box.lan", one)
          })
          .with_left_approval(LeftApproval {
            why: crate::LeftReason::Removed,
            ..left("pi.lan", one)
          });
        file.save(&before, &after).unwrap();
        let settings = file.load().unwrap();
        assert_eq!(settings, after);
        assert_eq!(settings.left_approvals().len(), 3);
        let less = settings.clone().without_left_approval("pi.lan", one);
        file.save(&settings, &less).unwrap();
        let settings = file.load().unwrap();
        assert_eq!(settings.left_approvals(), &after.left_approvals()[..2]);
        let none = settings
          .clone()
          .without_left_approval("pi.lan", two)
          .without_left_approval("box.lan", one);
        file.save(&settings, &none).unwrap();
        assert!(file.load().unwrap().left_approvals().is_empty());
        let saved = std::fs::read_to_string(file.path()).unwrap();
        assert!(saved.contains("# mine\nextra = 1"), "{saved}");
      }

      #[test]
      fn it_saves_again_after_the_largest_import() {
        let (_directory, file) = file("");
        let host = Host::new("box", "box.lan", crate::SourceType::Ssh).unwrap();
        let large = host.with_description("x".repeat(16 * 1024 * 1024));
        let before = Settings::default();
        let imported = before.clone().with_host(large).unwrap();
        file.save(&before, &imported).unwrap();
        file
          .save(&imported, &imported.clone().with_redraw(crate::Redraw::TWO))
          .unwrap();
        assert_eq!(file.load().unwrap().redraw(), crate::Redraw::TWO);
      }
    }

    mod themes {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_lies_beside_the_settings() {
        let (directory, file) = file("");
        assert_eq!(file.themes().folder(), &directory.path().join("nested/themes"));
      }
    }
  }
}
