use mako_model::{Bytes, Item, ItemId, ShownHost, ShownSource};
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

use crate::{Host, Settings, SourceType};

/// What a host on the watcher is to this Mako.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Match<'a> {
  /// The user sent it from here, or said that it is the same as this one.
  Linked(&'a Host),
  /// It looks like each of these. Only the user can say.
  Maybe(&'a [&'a Host]),
  /// Only the watcher has it.
  None,
}

/// The hosts on a watcher next to those of this Mako.
#[derive(Clone, Debug)]
pub struct Matches<'a> {
  /// The hosts of this Mako that are not on the watcher.
  alone: Vec<&'a Host>,
  linked: Vec<(ItemId, &'a Host)>,
  maybe: Vec<(ItemId, Vec<&'a Host>)>,
}

impl<'a> Matches<'a> {
  /// The hosts of this Mako that the watcher does not have, and that look like none of its own.
  pub fn alone(&self) -> &[&'a Host] {
    &self.alone
  }

  /// What a host of this Mako is on the watcher, if it is linked.
  pub fn link_of(&self, name: &str) -> Option<ItemId> {
    let mut linked = self.linked.iter();
    linked.find(|(_, host)| host.name() == name).map(|(id, _)| *id)
  }

  /// The hosts on the watcher that a host of this Mako looks like.
  pub fn maybe_of(&self, name: &str) -> impl Iterator<Item = ItemId> {
    let maybe = self.maybe.iter();
    maybe.filter_map(move |(id, hosts)| hosts.iter().any(|host| host.name() == name).then_some(*id))
  }

  /// What a host on the watcher is to this Mako.
  pub fn on_watcher(&self, id: ItemId) -> Match<'_> {
    if let Some((_, host)) = self.linked.iter().find(|(linked, _)| *linked == id) {
      return Match::Linked(host);
    }
    let maybe = self.maybe.iter().find(|(maybe, _)| *maybe == id);
    maybe.map_or(Match::None, |(_, hosts)| Match::Maybe(hosts))
  }
}

/// The ID of the file in which a watcher keeps its setup. Another watcher has another one.
pub type WatcherId = Bytes<16>;

/// The host on a watcher that a host of this Mako is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Link {
  pub host: ItemId,
  /// The version there after this Mako last sent or linked it.
  pub version: u64,
}

/// What this Mako knows of one of its hosts at one watcher.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Watched {
  watcher: WatcherId,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  link: Option<Link>,
  /// The hosts there that the user said are not this one.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  others: Vec<ItemId>,
}

impl Settings {
  /// The link of a host to one on this watcher, whether that one is still there or not.
  pub fn link(&self, name: &str, watcher: WatcherId) -> Option<Link> {
    let host = self.hosts().iter().find(|host| host.name() == name)?;
    host.watched_at(watcher)?.link
  }

  /// Finds which hosts on the watcher are hosts of this Mako. A like name or address alone is no link.
  pub fn matches(&self, watcher: WatcherId, on_watcher: &[Item<ShownHost>]) -> Matches<'_> {
    let link = |host: &Host| host.watched_at(watcher)?.link.map(|link| link.host);
    let mut matches = Matches {
      alone: Vec::new(),
      linked: Vec::new(),
      maybe: Vec::new(),
    };
    let mut free = Vec::new();
    for host in self.hosts() {
      let there = link(host).filter(|id| on_watcher.iter().any(|item| item.id() == *id));
      match there {
        // Two links to one host can only come from a hand that edited the file, and then the first counts.
        Some(id) if matches.linked.iter().all(|(linked, _)| *linked != id) => matches.linked.push((id, host)),
        _ => free.push(host),
      }
    }
    for item in on_watcher {
      if matches.linked.iter().any(|(id, _)| *id == item.id()) {
        continue;
      }
      let is_like = |host: &&Host| {
        let is_other = host
          .watched_at(watcher)
          .is_some_and(|at| at.others.contains(&item.id()));
        !is_other && is_alike(host, item.value())
      };
      let like: Vec<_> = free.iter().copied().filter(is_like).collect();
      if !like.is_empty() {
        matches.maybe.push((item.id(), like));
      }
    }
    let is_maybe = |host: &&Host| matches.maybe_of(host.name()).next().is_some();
    matches.alone = free.into_iter().filter(|host| !is_maybe(host)).collect();
    matches
  }

  /// Links a host to one on the watcher, after the user sent it or said that they are the same. Any other host that was
  /// linked to that one is not any more.
  pub fn with_link(mut self, name: &str, watcher: WatcherId, link: Link) -> Self {
    for host in &mut self.hosts {
      if host.name() == name {
        let at = host.watched_at_mut(watcher);
        at.link = Some(link);
        at.others.retain(|other| *other != link.host);
      } else {
        host.unlink(watcher, |old| old.host == link.host);
      }
    }
    self
  }

  /// Notes that a host is not the one on the watcher that it looks like.
  pub fn with_other(mut self, name: &str, watcher: WatcherId, other: ItemId) -> Self {
    if let Some(host) = self.hosts.iter_mut().find(|host| host.name() == name) {
      let at = host.watched_at_mut(watcher);
      if !at.others.contains(&other) {
        at.others.push(other);
      }
      host.unlink(watcher, |link| link.host == other);
    }
    self
  }

  /// Takes the link of a host back. The two can still look alike afterwards.
  pub fn without_link(mut self, name: &str, watcher: WatcherId) -> Self {
    for host in self.hosts.iter_mut().filter(|host| host.name() == name) {
      host.unlink(watcher, |_| true);
    }
    self
  }
}

impl Host {
  fn unlink(&mut self, watcher: WatcherId, is_gone: impl Fn(Link) -> bool) {
    for at in self.watched.iter_mut().filter(|at| at.watcher == watcher) {
      at.link = at.link.filter(|link| !is_gone(*link));
    }
    self.watched.retain(|at| at.link.is_some() || !at.others.is_empty());
  }

  fn watched_at(&self, watcher: WatcherId) -> Option<&Watched> {
    self.watched.iter().find(|at| at.watcher == watcher)
  }

  fn watched_at_mut(&mut self, watcher: WatcherId) -> &mut Watched {
    let at = self.watched.iter().position(|at| at.watcher == watcher);
    let at = at.unwrap_or_else(|| {
      self.watched.push(Watched {
        link: None,
        others: Vec::new(),
        watcher,
      });
      self.watched.len() - 1
    });
    &mut self.watched[at]
  }
}

/// Reads what is known of a host at each watcher, and leaves out what somebody damaged.
pub(crate) fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Watched>, D::Error> {
  #[derive(Deserialize)]
  #[serde(untagged)]
  enum Entry {
    Is(Watched),
    Other(IgnoredAny),
  }

  #[derive(Deserialize)]
  #[serde(untagged)]
  enum List {
    Is(Vec<Entry>),
    Other(IgnoredAny),
  }

  let List::Is(entries) = List::deserialize(deserializer)? else {
    return Ok(Vec::new());
  };
  let mut watched: Vec<Watched> = Vec::new();
  for entry in entries {
    if let Entry::Is(entry) = entry
      && watched.iter().all(|at| at.watcher != entry.watcher)
    {
      watched.push(entry);
    }
  }
  Ok(watched)
}

/// Whether two hosts have the same name, or the same source and address. The case of letters does not count.
fn is_alike(host: &Host, there: &ShownHost) -> bool {
  let source = match there.source() {
    ShownSource::Agent => SourceType::Agent,
    ShownSource::Ssh => SourceType::Ssh,
    ShownSource::TrueNas {
      ..
    } => SourceType::TrueNas,
  };
  let is_same = |one: &str, other: &str| one.to_lowercase() == other.to_lowercase();
  is_same(host.name(), there.name()) || host.source() == source && is_same(host.address(), there.address())
}

#[cfg(test)]
mod tests {
  use mako_model::{HostSource, WatchedHost};
  use pretty_assertions::assert_eq;

  use super::*;
  use crate::File;

  fn agent(name: &str, address: &str) -> Host {
    Host::new(name, address, SourceType::Agent).unwrap()
  }

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  const fn link(host: ItemId) -> Link {
    Link {
      host,
      version: 3,
    }
  }

  /// The names of the hosts that a host on the watcher is or may be.
  fn names(matches: &Matches<'_>, number: u8) -> (bool, Vec<String>) {
    match matches.on_watcher(id(number)) {
      Match::Linked(host) => (true, vec![host.name().clone()]),
      Match::Maybe(hosts) => (false, hosts.iter().map(|host| host.name().clone()).collect()),
      Match::None => (false, Vec::new()),
    }
  }

  fn settings(hosts: &[(&str, &str)]) -> Settings {
    hosts.iter().fold(Settings::default(), |settings, (name, address)| {
      settings.with_host(agent(name, address)).unwrap()
    })
  }

  fn there(number: u8, name: &str, address: &str) -> Item<ShownHost> {
    Item::new(id(number), WatchedHost::new(name, address, HostSource::Agent).shown())
  }

  fn watcher(number: u8) -> WatcherId {
    format!("{number:032x}").try_into().unwrap()
  }

  mod matches {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_asks_about_each_host_that_fits_and_links_none() {
      let settings = settings(&[
        ("NAS", "other.lan"),
        ("desk", "Box.lan"),
        ("shelf", "box.lan"),
        ("pi", "pi.lan"),
      ]);
      let on_watcher = [
        there(1, "nas", "nas.lan"),
        there(2, "box", "box.lan"),
        there(3, "new", "new.lan"),
      ];
      let matches = settings.matches(watcher(1), &on_watcher);
      assert_eq!(names(&matches, 1), (false, vec!["NAS".to_owned()]));
      assert_eq!(names(&matches, 2), (false, vec!["desk".to_owned(), "shelf".to_owned()]));
      assert_eq!(matches.on_watcher(id(3)), Match::None);
      let alone: Vec<_> = matches.alone().iter().map(|host| host.name().as_str()).collect();
      assert_eq!(alone, ["pi"]);
      assert_eq!(matches.maybe_of("desk").collect::<Vec<_>>(), [id(2)]);
      assert_eq!(
        (matches.link_of("desk"), settings.link("desk", watcher(1))),
        (None, None)
      );
    }

    #[test]
    fn it_ends_a_link_to_a_host_that_is_gone() {
      let settings = settings(&[("nas", "nas.lan")]).with_link("nas", watcher(1), link(id(1)));
      assert_eq!(settings.matches(watcher(1), &[]).alone().len(), 1);
      let sent_again = [there(2, "nas", "nas.lan")];
      let matches = settings.matches(watcher(1), &sent_again);
      assert_eq!(names(&matches, 2), (false, vec!["nas".to_owned()]));
    }

    #[test]
    fn it_follows_a_host_and_not_its_name() {
      let settings = settings(&[("nas", "nas.lan")]).with_link("nas", watcher(1), link(id(1)));
      let settings = settings.with_changed_host("nas", agent("old", "old.lan")).unwrap();
      let settings = settings.with_host(agent("nas", "nas.lan")).unwrap();
      let on_watcher = [there(1, "nas", "nas.lan")];
      let matches = settings.matches(watcher(1), &on_watcher);
      assert_eq!(names(&matches, 1), (true, vec!["old".to_owned()]));
      assert_eq!(matches.link_of("old"), Some(id(1)));
      assert_eq!(matches.alone()[0].name(), "nas");
      let gone = settings.without_host("old").with_host(agent("old", "old.lan")).unwrap();
      assert_eq!(gone.link("old", watcher(1)), None);
    }

    #[test]
    fn it_keeps_what_belongs_to_another_watcher() {
      let settings = settings(&[("nas", "nas.lan")])
        .with_link("nas", watcher(1), link(id(1)))
        .with_other("nas", watcher(2), id(1));
      let on_watcher = [there(1, "nas", "nas.lan")];
      assert_eq!(
        names(&settings.matches(watcher(1), &on_watcher), 1),
        (true, vec!["nas".to_owned()])
      );
      assert_eq!(names(&settings.matches(watcher(2), &on_watcher), 1), (false, vec![]));
      assert_eq!(
        names(&settings.matches(watcher(3), &on_watcher), 1),
        (false, vec!["nas".to_owned()])
      );
    }

    #[test]
    fn it_lets_two_makos_name_a_host_their_own_way() {
      let on_watcher = [there(1, "nas", "nas.lan")];
      for name in ["nas", "storage"] {
        let settings = settings(&[(name, "192.0.2.7")]).with_link(name, watcher(1), link(id(1)));
        let matches = settings.matches(watcher(1), &on_watcher);
        assert_eq!(names(&matches, 1), (true, vec![name.to_owned()]));
      }
    }
  }

  mod with_link {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_answers_the_question_and_can_be_undone() {
      let settings = settings(&[("a", "box.lan"), ("b", "box.lan")]);
      let on_watcher = [there(1, "box", "box.lan")];
      let both = (false, vec!["a".to_owned(), "b".to_owned()]);
      let settings = settings.with_other("a", watcher(1), id(1));
      assert_eq!(
        names(&settings.matches(watcher(1), &on_watcher), 1),
        (false, vec!["b".to_owned()])
      );
      let settings = settings.with_link("a", watcher(1), link(id(1)));
      assert_eq!(settings.link("a", watcher(1)), Some(link(id(1))));
      let moved = settings.with_link("b", watcher(1), link(id(1)));
      assert_eq!(
        (moved.link("a", watcher(1)), moved.link("b", watcher(1))),
        (None, Some(link(id(1))))
      );
      let undone = moved.without_link("b", watcher(1));
      assert_eq!(names(&undone.matches(watcher(1), &on_watcher), 1), both);
    }
  }

  #[test]
  fn it_stays_in_the_file_and_a_damaged_one_counts_as_none() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let host = "[[hosts]]\nname = 'nas'\naddress = 'nas.lan'\nsource = 'agent'\n";
    std::fs::write(&path, host).unwrap();
    let file = File::new(Some(path.clone())).unwrap();
    let before = file.load().unwrap();
    let linked = before.clone().with_link("nas", watcher(1), link(id(1)));
    let after = linked
      .with_other("nas", watcher(1), id(2))
      .with_other("nas", watcher(2), id(3));
    file.save(&before, &after).unwrap();
    assert_eq!(file.load().unwrap(), after);
    let renamed = after
      .clone()
      .with_changed_host("nas", Host::new("shelf", "nas", SourceType::Ssh).unwrap())
      .unwrap();
    file.save(&after, &renamed).unwrap();
    assert_eq!(file.load().unwrap(), renamed);
    assert_eq!(renamed.link("shelf", watcher(1)), Some(link(id(1))));
    let good = format!(
      "{{ watcher = '{}', link = {{ host = '{}', version = 3 }} }}",
      watcher(1),
      id(1)
    );
    for (damaged, expected) in [
      ("1".to_owned(), None),
      ("[1, 'x']".to_owned(), None),
      (format!("[{{ watcher = 'x' }}, {good}]"), Some(link(id(1)))),
      (format!("[{}]", good.replace("version = 3", "version = -3")), None),
    ] {
      std::fs::write(&path, format!("{host}watched = {damaged}\n")).unwrap();
      let settings = file.load().unwrap();
      assert_eq!(
        (settings.hosts().len(), settings.link("nas", watcher(1))),
        (1, expected),
        "{damaged}"
      );
    }
  }
}
