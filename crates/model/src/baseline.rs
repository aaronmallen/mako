use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
  Container, Disk, Entry, EntryKind, Inventory, Line, Look, Package, Part, Port, Sign, inventory::by_key,
  names::clean_name, size,
};

/// Some systems count only the memory that the kernel leaves over, which moves a little with each kernel. Less than this
/// part of the memory is no change.
const MEMORY_DRIFT: u64 = 33;
/// The programs that hold a port for another one until somebody connects.
pub(crate) const STARTERS: [&str; 2] = ["launchd", "systemd"];

/// What the looks at a host so far add up to. A new look is compared with this, and gives the next one.
///
/// Each part keeps its last good look, so a look that failed changes nothing and the next good one is compared with what
/// was there before.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Baseline {
  apps: Option<Known<Vec<Container>>>,
  containers: BTreeMap<String, Known<Vec<Container>>>,
  facts: BTreeMap<Fact, Known<Vec<String>>>,
  /// Whether a look came before.
  has_started: bool,
  /// The memory that the facts show, in bytes.
  memory: u64,
  ports: Option<Known<Vec<Port>>>,
  software: BTreeMap<String, Known<Vec<Package>>>,
  /// The ports that one look saw or missed, and that the next one decides on.
  waiting: Vec<Waiting>,
}

impl Baseline {
  /// Compares a new look with those before it. It gives what changed, the oldest first, and what to compare the next
  /// look with.
  pub fn compare(&self, look: &Look) -> (Self, Vec<Entry>) {
    let mut found = Found::new(look.at());
    if !self.has_started {
      found.is_first = true;
      found.marks.push(Entry::new(EntryKind::Started, look.at(), look.at()));
    }
    let mut next = self.clone();
    next.clean_names();
    next.has_started = true;
    let inventory = &look.inventory().clone().with_clean_names();
    for source in inventory.software() {
      let known = next.software.remove(source.name());
      let name = format!("Packages of {}", source.name());
      let known = found.follow(known, list(source.items()), &name, |found, from, old, new| {
        found.packages(from, source.name(), old, new);
      });
      next.software.extend(known.map(|known| (source.name().clone(), known)));
    }
    for source in inventory.containers() {
      let known = next.containers.remove(source.name());
      let known = found.follow(known, list(source.items()), "Containers", Found::containers);
      next
        .containers
        .extend(known.map(|known| (source.name().clone(), known)));
    }
    next.apps = found.follow(next.apps, list(inventory.apps()), "Apps", Found::apps);
    next.compare_ports(&mut found, list(inventory.ports()));
    if let Some(memory) = inventory.facts().memory().read()
      && memory.abs_diff(next.memory) > next.memory / MEMORY_DRIFT
    {
      next.memory = *memory;
    }
    for (fact, values) in facts(inventory, next.memory) {
      let known = next.facts.remove(&fact);
      let known = found.follow(known, values, fact.plural(), |found, from, old, new| {
        found.facts(from, fact, old, new);
      });
      next.facts.extend(known.map(|known| (fact, known)));
    }
    (next, found.entries())
  }

  /// Whether another look that finds the same would change nothing but the time.
  pub const fn is_settled(&self) -> bool {
    self.has_started && self.waiting.is_empty()
  }

  /// Names all as a new look does. One saved before can hold names as the host sent them, and would look changed.
  fn clean_names(&mut self) {
    let containers = self.apps.iter_mut().chain(self.containers.values_mut());
    containers
      .flat_map(|known| &mut known.value)
      .for_each(Container::clean_names);
    for (fact, known) in &mut self.facts {
      for value in &mut known.value {
        // A new look cleans the name of a disk before its size comes behind it.
        let sized = value.rsplit_once(", ");
        if let Some((name, size)) = sized.filter(|(_, size)| *fact == Fact::Disk && size.ends_with("iB")) {
          let mut name = name.to_owned();
          clean_name(&mut name);
          *value = format!("{name}, {size}");
        } else {
          clean_name(value);
        }
      }
    }
    let packages = self.software.values_mut().flat_map(|known| &mut known.value);
    packages.for_each(Package::clean_names);
    let ports = self.ports.iter_mut().flat_map(|known| &mut known.value);
    let waiting = self.waiting.iter_mut().map(|waiting| &mut waiting.port);
    ports.chain(waiting).for_each(Port::clean_names);
  }

  /// Takes a port as open once two looks in a row saw it, and as closed once two in a row did not.
  fn compare_ports(&mut self, found: &mut Found, ports: Option<Vec<Port>>) {
    let Some(ports) = ports else {
      return;
    };
    let waiting = std::mem::take(&mut self.waiting);
    let mut waited = HashMap::new();
    for waiting in &waiting {
      waited.entry((waiting.port.key(), waiting.is_open)).or_insert(waiting);
    }
    // What was open the first time was so before, but whether it stays takes a second look too.
    let is_silent = self.ports.is_none();
    if is_silent && !found.is_first && !ports.is_empty() {
      found.known.insert("Ports".into());
    }
    let known = self.ports.take();
    let from = known.as_ref().map_or(found.at, |known| known.at);
    let (mut open, mut open_keys) = (Vec::new(), HashSet::new());
    let now = by_key(&ports);
    for old in known.into_iter().flat_map(|known| known.value) {
      if let Some(new) = now.get(&old.key()) {
        open_keys.insert(old.key());
        open.push(found.program(from, &old, new));
      } else if let Some(waited) = waited.get(&(old.key(), false)) {
        let was = old.program().as_ref();
        let text = format!(
          "Port closed: {old}, {}",
          was.map_or("program not known".into(), |program| format!("was {program}"))
        );
        found
          .at_window(waited.from, waited.to)
          .ports
          .push(Line::new(Sign::Went, text));
      } else {
        self
          .waiting
          .push(Waiting::new(old.clone(), false, false, from, found.at));
        open_keys.insert(old.key());
        open.push(old);
      }
    }
    for new in ports {
      if open_keys.contains(&new.key()) {
        continue;
      }
      let Some(waited) = waited.get(&(new.key(), true)) else {
        self.waiting.push(Waiting::new(new, true, is_silent, from, found.at));
        continue;
      };
      if !waited.is_silent {
        let by = new.program().as_ref();
        let text = format!(
          "Port opened: {new}, {}",
          by.map_or("program not known".into(), |program| format!("by {program}"))
        );
        found
          .at_window(waited.from, waited.to)
          .ports
          .push(Line::new(Sign::Came, text));
      }
      open_keys.insert(new.key());
      open.push(new);
    }
    open.sort_by_key(Port::key);
    self.ports = Some(Known {
      at: found.at,
      value: open,
    });
  }
}

/// A fact that the log follows.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Fact {
  Address,
  Computer,
  Cpu,
  Disk,
  Gpu,
  Kernel,
  Memory,
  System,
}

impl Fact {
  /// What a mark calls it, or nothing for one that tells nothing by being there.
  const fn plural(self) -> &'static str {
    match self {
      Self::Address => "Addresses",
      Self::Disk => "Disks",
      Self::Gpu => "GPUs",
      Self::Computer | Self::Cpu | Self::Kernel | Self::Memory | Self::System => "",
    }
  }

  const fn singular(self) -> &'static str {
    match self {
      Self::Address => "Address",
      Self::Computer => "Computer",
      Self::Cpu => "CPU",
      Self::Disk => "Disk",
      Self::Gpu => "GPU",
      Self::Kernel => "Kernel",
      Self::Memory => "Memory",
      Self::System => "System",
    }
  }
}

/// The changes of one look, by the two looks that each happened between.
struct Found {
  at: i64,
  is_first: bool,
  known: BTreeSet<String>,
  marks: Vec<Entry>,
  windows: BTreeMap<(i64, i64), Window>,
}

impl Found {
  const fn new(at: i64) -> Self {
    Self {
      at,
      is_first: false,
      known: BTreeSet::new(),
      marks: Vec::new(),
      windows: BTreeMap::new(),
    }
  }

  fn apps(&mut self, from: i64, old: &[Container], new: &[Container]) {
    let version = |app: &Container| app.version().clone().unwrap_or_default();
    for (name, old, new) in pairs(old, new, Container::name) {
      let line = match (old, new) {
        (None, Some(new)) => Line::new(Sign::Came, spaced(&["App came:", name, &version(new)])),
        (Some(old), None) => Line::new(Sign::Went, spaced(&["App went:", name, &version(old)])),
        (Some(old), Some(new)) => {
          // Without a version of the program, the version is the revision. That says nothing about an update.
          let is_other = |one: &Container, two: &Container| one.revision().is_none() && one.version() == two.revision();
          if is_other(old, new) || is_other(new, old) {
            continue;
          }
          let changed = |old: &Option<String>, new: &Option<String>| {
            let both = old.clone().zip(new.clone());
            both.filter(|(old, new)| old != new)
          };
          let line = if let Some((old, new)) = changed(old.version(), new.version()) {
            format!("App {name}: {old} → {new}")
          } else if let Some((old, new)) = changed(old.revision(), new.revision()) {
            format!("App {name}: revision {old} → {new}")
          } else {
            continue;
          };
          Line::new(Sign::Changed, line)
        }
        (None, None) => continue,
      };
      self.now(from).apps.push(line);
    }
  }

  fn at_window(&mut self, from: i64, to: i64) -> &mut Window {
    self.windows.entry((to, from)).or_default()
  }

  fn containers(&mut self, from: i64, old: &[Container], new: &[Container]) {
    let with_image = |words: &str, name: &str, container: &Container| match container.image_name() {
      Some(image) => format!("{words} {name}, image {image}"),
      None => format!("{words} {name}"),
    };
    for (name, old, new) in pairs(old, new, Container::name) {
      let line = match (old, new) {
        (None, Some(new)) => Line::new(Sign::Came, with_image("Container came:", name, new)),
        (Some(old), None) => Line::new(Sign::Went, with_image("Container went:", name, old)),
        (Some(old), Some(new)) => {
          let names = old.image_name().zip(new.image_name()).filter(|(old, new)| old != new);
          let digests = || {
            let digests = old.digest().clone().zip(new.digest().clone());
            digests.filter(|(old, new)| old != new)
          };
          let Some((old, new)) = names.or_else(digests) else {
            continue;
          };
          Line::new(
            Sign::Changed,
            format!("Container {name} runs another image: {old} → {new}"),
          )
        }
        (None, None) => continue,
      };
      self.now(from).containers.push(line);
    }
  }

  fn entries(mut self) -> Vec<Entry> {
    if !self.known.is_empty() && !self.is_first {
      let parts = std::mem::take(&mut self.known).into_iter().collect();
      self.marks.push(Entry::new(EntryKind::Known(parts), self.at, self.at));
    }
    let windows = self.windows.into_iter().map(|((to, from), window)| {
      let (chosen, others) = (window.chosen, window.others);
      let lines = [chosen, window.containers, window.apps, window.ports, window.facts];
      Entry::new(EntryKind::Changes, from, to)
        .with_lines(lines.into_iter().flatten().collect())
        .with_others(others)
    });
    windows.chain(self.marks).collect()
  }

  fn facts(&mut self, from: i64, fact: Fact, old: &[String], new: &[String]) {
    let without = |all: &[String], taken: &[String]| {
      let mut left = all.to_vec();
      for value in taken {
        if let Some(at) = left.iter().position(|other| other == value) {
          left.remove(at);
        }
      }
      left.sort();
      left
    };
    let (mut went, mut came) = (without(old, new).into_iter(), without(new, old).into_iter());
    let name = fact.singular();
    loop {
      let line = match (went.next(), came.next()) {
        (Some(old), Some(new)) if fact == Fact::Gpu => {
          self
            .now(from)
            .facts
            .push(Line::new(Sign::Went, format!("GPU went: {old}")));
          Line::new(Sign::Came, format!("GPU came: {new}"))
        }
        (Some(old), Some(new)) if fact == Fact::Disk => {
          Line::new(Sign::Changed, format!("Disk swapped: {old} → {new}"))
        }
        (Some(old), Some(new)) => Line::new(Sign::Changed, format!("{name}: {old} → {new}")),
        (Some(old), None) => Line::new(Sign::Went, format!("{name} went: {old}")),
        (None, Some(new)) => Line::new(Sign::Came, format!("{name} came: {new}")),
        (None, None) => return,
      };
      self.now(from).facts.push(line);
    }
  }

  /// Compares one part with its last good look, and returns the look to keep. A part that this look could not read
  /// keeps the old one.
  fn follow<T>(
    &mut self,
    known: Option<Known<Vec<T>>>,
    now: Option<Vec<T>>,
    name: &str,
    compare: impl FnOnce(&mut Self, i64, &[T], &[T]),
  ) -> Option<Known<Vec<T>>> {
    let Some(value) = now else {
      return known;
    };
    match known {
      Some(known) => compare(self, known.at, &known.value, &value),
      None if !value.is_empty() && !name.is_empty() => {
        self.known.insert(name.to_owned());
      }
      None => {}
    }
    Some(Known {
      at: self.at,
      value,
    })
  }

  fn now(&mut self, from: i64) -> &mut Window {
    self.at_window(from, self.at)
  }

  fn packages(&mut self, from: i64, source: &str, old: &[Package], new: &[Package]) {
    if old == new {
      return;
    }
    let mut names: BTreeMap<&str, [Vec<&Package>; 2]> = BTreeMap::new();
    for (at, packages) in [old, new].into_iter().enumerate() {
      for package in packages {
        names.entry(package.name()).or_default()[at].push(package);
      }
    }
    for (name, [old, new]) in names {
      let versions = |packages: &[&Package]| {
        packages
          .iter()
          .map(|package| package.version().clone())
          .collect::<Vec<_>>()
      };
      let (before, after) = (versions(&old), versions(&new));
      let went = before.iter().filter(|version| !after.contains(version));
      let came = after.iter().filter(|version| !before.contains(version));
      let lines: Vec<Line> = if let ([before], [after]) = (&before[..], &after[..]) {
        // A version that was not there before says nothing about the program.
        let versions = before
          .as_ref()
          .zip(after.as_ref())
          .filter(|(before, after)| before != after);
        let line = versions.map(|(before, after)| {
          let word = if is_older(after, before) { "Set back" } else { "Updated" };
          Line::new(Sign::Changed, format!("{word} {name} {before} → {after} ({source})"))
        });
        line.into_iter().collect()
      } else {
        let line = |sign, word, version: &Option<String>| {
          let version = version.as_deref().unwrap_or_default();
          Line::new(sign, spaced(&[word, name, version, &format!("({source})")]))
        };
        let came = came.map(|version| line(Sign::Came, "Installed", version));
        came
          .chain(went.map(|version| line(Sign::Went, "Removed", version)))
          .collect()
      };
      if lines.is_empty() {
        continue;
      }
      let is_chosen = old.iter().chain(&new).any(|package| package.is_chosen() == Some(true));
      let window = self.now(from);
      if is_chosen {
        &mut window.chosen
      } else {
        &mut window.others
      }
      .extend(lines);
    }
  }

  /// Returns a port that is still open as the next look should know it, with the last program that anyone saw there.
  fn program(&mut self, from: i64, old: &Port, new: &Port) -> Port {
    let (Some(was), Some(is)) = (old.program(), new.program()) else {
      let program = new.program().clone().or_else(|| old.program().clone());
      return new.clone().with_program(program);
    };
    let is_handed_over = [was, is].iter().any(|name| STARTERS.contains(&name.as_str()));
    if was != is && !is_handed_over {
      let text = format!("Port {new} now belongs to {is}, was {was}");
      self.now(from).ports.push(Line::new(Sign::Changed, text));
    }
    new.clone()
  }
}

/// A part of a host as its last good look saw it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Known<T> {
  at: i64,
  value: T,
}

/// A port that one look saw open for the first time, or missed for the first time.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Waiting {
  from: i64,
  is_open: bool,
  /// Whether it was open when Mako first looked, so that nothing opened it.
  is_silent: bool,
  port: Port,
  to: i64,
}

impl Waiting {
  const fn new(port: Port, is_open: bool, is_silent: bool, from: i64, to: i64) -> Self {
    Self {
      from,
      is_open,
      is_silent,
      port,
      to,
    }
  }
}

/// The lines of one entry, in the order that the log shows them.
#[derive(Default)]
struct Window {
  apps: Vec<Line>,
  chosen: Vec<Line>,
  containers: Vec<Line>,
  facts: Vec<Line>,
  others: Vec<Line>,
  ports: Vec<Line>,
}

/// The facts of a look, or nothing for one that this look says nothing about.
fn facts(inventory: &Inventory, memory: u64) -> [(Fact, Option<Vec<String>>); 8] {
  let facts = inventory.facts();
  let one = |part: &Part<String>| part.read().map(|value| vec![value.clone()]);
  [
    (Fact::System, one(facts.system())),
    (Fact::Kernel, one(facts.kernel())),
    (Fact::Computer, one(facts.computer())),
    (Fact::Cpu, one(facts.cpu())),
    (Fact::Memory, facts.memory().read().map(|_| vec![size(memory)])),
    (
      Fact::Disk,
      list(facts.disks()).map(|disks| disks.iter().map(Disk::to_string).collect()),
    ),
    (Fact::Gpu, list(facts.gpus())),
    // A host with no address is off the network for a moment.
    (Fact::Address, facts.addresses().read().cloned()),
  ]
}

/// Whether one version comes before another, as far as their numbers tell. Two hashes, for one, say nothing.
fn is_older(version: &str, than: &str) -> bool {
  // Debian leaves out an epoch of zero.
  let split = |version| -> (u64, &str) {
    let parts = str::split_once(version, ':').and_then(|(epoch, rest)| Some((epoch.parse().ok()?, rest)));
    parts.unwrap_or((0, version))
  };
  let ((epoch, version), (than_epoch, than)) = (split(version), split(than));
  if epoch != than_epoch {
    return epoch < than_epoch;
  }
  let words = |version: &str| -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for character in version.chars() {
      let is_same = words.last().is_some_and(|word| {
        word.chars().last().is_some_and(|last| {
          last.is_ascii_digit() == character.is_ascii_digit() && last.is_alphanumeric() == character.is_alphanumeric()
        })
      });
      match words.last_mut() {
        Some(word) if is_same => word.push(character),
        _ => words.push(character.to_string()),
      }
    }
    words
  };
  let (left, right) = (words(version), words(than));
  let difference = left.iter().zip(&right).find(|(left, right)| left != right);
  let numbers = difference.and_then(|(left, right)| left.parse::<u128>().ok().zip(right.parse::<u128>().ok()));
  match (difference, numbers) {
    (_, Some((left, right))) => left < right,
    (Some(_), None) => false,
    // `1.2` comes before `1.2.1`.
    (None, _) => left.len() < right.len() && right[left.len()] == ".",
  }
}

/// What a look says about a list: nothing when it could not read it, and an empty one when the host has none.
fn list<T: Clone>(part: &Part<Vec<T>>) -> Option<Vec<T>> {
  match part {
    Part::Failed(_) | Part::NoAccess(_) | Part::NotOffered => None,
    Part::Missing => Some(Vec::new()),
    Part::Read(items) => Some(items.clone()),
  }
}

/// Finds what has the same name in two lists, in the order of the names. Of two with the same name in one list, it takes
/// the first.
fn pairs<'a, T>(old: &'a [T], new: &'a [T], name: fn(&T) -> &String) -> Vec<(&'a str, Option<&'a T>, Option<&'a T>)> {
  let mut pairs: BTreeMap<&str, [Option<&T>; 2]> = BTreeMap::new();
  for (at, items) in [old, new].into_iter().enumerate() {
    for item in items {
      pairs.entry(name(item)).or_default()[at].get_or_insert(item);
    }
  }
  let pairs = pairs.into_iter();
  pairs.map(|(name, [old, new])| (name, old, new)).collect()
}

/// Joins words with a space, and leaves out the empty ones.
fn spaced(words: &[&str]) -> String {
  let words: Vec<&str> = words.iter().filter(|word| !word.is_empty()).copied().collect();
  words.join(" ")
}

#[cfg(test)]
mod tests {
  use super::*;

  mod baseline {
    use super::*;

    mod compare {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Facts, Protocol, Reach, Source};

      fn apt(packages: &[(&str, &str, bool)]) -> Inventory {
        let packages = packages.iter();
        let packages =
          packages.map(|(name, version, is_chosen)| Package::new(*name, Some((*version).to_owned()), Some(*is_chosen)));
        software(Part::Read(packages.collect()))
      }

      fn container(name: &str, image: &str, version: &str) -> Container {
        Container::default()
          .with_name(name.into())
          .with_image(Some(image.into()))
          .with_version(Some(version.into()))
      }

      fn docker(part: Part<Vec<Container>>) -> Inventory {
        Inventory::default().with_containers(vec![Source::new("Docker", part)])
      }

      /// Looks at one host after another, and gives what each look found in the words of the log.
      fn follow(looks: impl IntoIterator<Item = Inventory>) -> Vec<Vec<String>> {
        let mut baseline = Baseline::default();
        let looks = looks.into_iter().zip(1..).map(|(inventory, at)| {
          // The callers keep it over a restart.
          let kept = serde_json::from_str::<Baseline>(&serde_json::to_string(&baseline).unwrap()).unwrap();
          let (next, entries) = kept.compare(&Look::new(at, inventory));
          baseline = next;
          entries.iter().flat_map(words).collect()
        });
        looks.collect()
      }

      fn open(ports: &[(u16, Option<&str>)]) -> Inventory {
        let ports = ports.iter();
        let ports = ports.map(|(number, program)| {
          Port::new(*number, Protocol::Tcp, Reach::Any).with_program(program.map(str::to_owned))
        });
        Inventory::default().with_ports(Part::Read(ports.collect()))
      }

      fn software(part: Part<Vec<Package>>) -> Inventory {
        Inventory::default().with_software(vec![Source::new("apt", part)])
      }

      fn words(entry: &Entry) -> Vec<String> {
        let window = format!("{}-{}", entry.from(), entry.to());
        let lines = entry.lines().iter().map(|line| (line, ""));
        let others = entry.others().iter().map(|line| (line, " other"));
        let mark = (*entry.kind() != EntryKind::Changes).then(|| format!("{window} {:?}", entry.kind()));
        let lines = lines.chain(others);
        let lines = lines.map(|(line, kind)| format!("{window}{kind} {} {}", line.sign(), line.text()));
        lines.chain(mark).collect()
      }

      /// Mako and the agent saved the names as they came before they cleaned them.
      #[test]
      fn it_finds_nothing_after_a_look_that_was_saved_with_marks_in_its_names() {
        for name in ["na\n\u{202e}me", &"a".repeat(300), &"b".repeat(256), " two  spaces "] {
          let port = Port::new(22, Protocol::Tcp, Reach::Any).with_program(Some(name.into()));
          let facts = Facts::default()
            .with_disks(Part::Read(vec![Disk::new(name, Some(1 << 40)), Disk::new(name, None)]))
            .with_system(Part::Read(name.into()));
          let inventory = Inventory::default()
            .with_apps(Part::Read(vec![container(name, name, name)]))
            .with_containers(vec![Source::new(
              "Docker",
              Part::Read(vec![container(name, name, name)]),
            )])
            .with_facts(facts)
            .with_ports(Part::Read(vec![port]))
            .with_software(vec![Source::new(
              "apt",
              Part::Read(vec![Package::new(name, Some(name.into()), None)]),
            )]);
          let look = Look::new(2, inventory.clone());
          let (clean, _) = Baseline::default().compare(&look).0.compare(&look);
          // The same look as a Mako from before saved it, with each name as it came.
          let as_it_came = |known: &mut Known<Vec<Container>>| known.value = vec![container(name, name, name)];
          let mut saved = clean.clone();
          saved.apps.iter_mut().for_each(as_it_came);
          saved.containers.values_mut().for_each(as_it_came);
          saved
            .ports
            .iter_mut()
            .for_each(|known| known.value = inventory.ports().read().unwrap().clone());
          saved
            .software
            .values_mut()
            .for_each(|known| known.value = vec![Package::new(name, Some(name.into()), None)]);
          for (fact, values) in super::super::super::facts(&inventory, 0) {
            if let Some((known, values)) = saved.facts.get_mut(&fact).zip(values) {
              known.value = values;
            }
          }
          let (next, entries) = saved.compare(&look);
          assert_eq!(entries, [], "{name:?}");
          assert_eq!(next, clean);
        }
      }

      #[test]
      fn it_finds_nothing_in_a_look_that_is_the_same() {
        let one = apt(&[("a", "1", true), ("b", "1", false)]);
        let turned = apt(&[("b", "1", true), ("a", "1", false)]);
        assert_eq!(follow([one, turned])[1], Vec::<String>::new());
      }

      #[test]
      fn it_gives_another_program_behind_a_port() {
        let looks = follow([
          open(&[(80, None)]),
          open(&[(80, None)]),
          open(&[(80, Some("nginx"))]),
          open(&[(80, None)]),
          open(&[(80, Some("systemd"))]),
          open(&[(80, Some("caddy"))]),
          open(&[(80, Some("nginx"))]),
        ]);
        assert_eq!(looks[1..6].concat(), Vec::<String>::new());
        assert_eq!(looks[6], ["6-7 ~ Port 80/tcp now belongs to nginx, was caddy"]);
      }

      #[test]
      fn it_gives_each_fact_that_changed() {
        let facts = |system: &str, memory, disks: &[&str], gpus: &[&str], addresses: &[&str]| {
          let all = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect::<Vec<_>>();
          let disks = disks.iter().map(|name| Disk::new(*name, None)).collect();
          Inventory::default().with_facts(
            Facts::default()
              .with_addresses(Part::Read(all(addresses)))
              .with_disks(Part::Read(disks))
              .with_gpus(Part::Read(all(gpus)))
              .with_memory(Part::Read(memory))
              .with_system(Part::Read(system.into())),
          )
        };
        let looks = follow([
          facts(
            "Debian 12",
            8 << 30,
            &["A", "A", "B"],
            &["Arc"],
            &["192.0.2.30", "192.0.2.9"],
          ),
          facts(
            "Debian 12",
            (8 << 30) + (100 << 20),
            &["B", "A", "A"],
            &["Arc"],
            &["192.0.2.9", "192.0.2.30"],
          ),
          facts(
            "Debian 13",
            16 << 30,
            &["A", "C"],
            &["RTX"],
            &["192.0.2.9", "192.0.2.31"],
          ),
        ]);
        assert_eq!(looks[1], Vec::<String>::new());
        assert_eq!(
          looks[2],
          [
            "2-3 ~ System: Debian 12 → Debian 13",
            "2-3 ~ Memory: 8 GiB → 16 GiB",
            "2-3 ~ Disk swapped: A → C",
            "2-3 − Disk went: B",
            "2-3 − GPU went: Arc",
            "2-3 + GPU came: RTX",
            "2-3 ~ Address: 192.0.2.30 → 192.0.2.31",
          ]
        );
      }

      #[test]
      fn it_gives_the_revision_of_an_app_only_when_its_version_stays() {
        let line = |old: [Option<&str>; 2], new: [Option<&str>; 2]| {
          let looks = [old, new].map(|[version, revision]| {
            let app = Container::default()
              .with_name("plex".into())
              .with_revision(revision.map(Into::into))
              .with_version(version.map(Into::into));
            Inventory::default().with_apps(Part::Read(vec![app]))
          });
          follow(looks)[1].join(", ")
        };
        let (version, revision) = (Some("1.41.2"), Some("1.0.14"));
        for (new, said) in [
          ([version, Some("1.0.15")], "1-2 ~ App plex: revision 1.0.14 → 1.0.15"),
          ([Some("1.41.3"), Some("1.0.15")], "1-2 ~ App plex: 1.41.2 → 1.41.3"),
          ([version, revision], ""),
          // One of the two is not there any more.
          ([version, None], ""),
          ([None, revision], ""),
          ([revision, None], ""),
        ] {
          assert_eq!(line([version, revision], new), said, "{new:?}");
          if said.is_empty() {
            assert_eq!(line(new, [version, revision]), "", "{new:?}");
          }
        }
        // A look of an older Mako has no revision.
        assert_eq!(
          line([version, None], [Some("1.41.3"), revision]),
          "1-2 ~ App plex: 1.41.2 → 1.41.3"
        );
      }

      #[test]
      fn it_gives_what_happened_to_apps() {
        let app = |name: &str, version: &str| {
          Container::default()
            .with_name(name.into())
            .with_version(Some(version.into()))
        };
        let apps = |apps| Inventory::default().with_apps(Part::Read(apps));
        let looks = follow([
          apps(vec![app("nextcloud", "30.0.2"), app("plex", "1.41.2")]),
          apps(vec![app("plex", "1.41.3"), app("immich", "1.123.0")]),
        ]);
        assert_eq!(
          looks[1],
          [
            "1-2 + App came: immich 1.123.0",
            "1-2 − App went: nextcloud 30.0.2",
            "1-2 ~ App plex: 1.41.2 → 1.41.3",
          ]
        );
      }

      #[test]
      fn it_gives_what_happened_to_containers() {
        let latest = |digest: &str| container("watchtower", "watchtower", "latest").with_digest(Some(digest.into()));
        let looks = follow([
          docker(Part::Read(vec![
            container("jellyfin", "jellyfin/jellyfin", "10.10.2"),
            container("portainer", "portainer-ce", "2.21.4"),
            container("stopped", "nginx", "1").with_is_running(true),
            latest("sha256:aa"),
          ])),
          docker(Part::Read(vec![
            container("uptime-kuma", "uptime-kuma", "1.23.16"),
            latest("sha256:bb"),
            container("stopped", "nginx", "1"),
            container("jellyfin", "jellyfin/jellyfin", "10.10.3"),
          ])),
        ]);
        assert_eq!(
          looks[1],
          [
            "1-2 ~ Container jellyfin runs another image: jellyfin/jellyfin:10.10.2 → jellyfin/jellyfin:10.10.3",
            "1-2 − Container went: portainer, image portainer-ce:2.21.4",
            "1-2 + Container came: uptime-kuma, image uptime-kuma:1.23.16",
            "1-2 ~ Container watchtower runs another image: sha256:aa → sha256:bb",
          ]
        );
      }

      #[test]
      fn it_gives_what_happened_to_software() {
        let looks = follow([
          apt(&[
            ("docker-ce", "27.3.1", true),
            ("htop", "3.3.0", true),
            ("libssl3", "3.0.14", false),
            ("linux-image", "6.1", false),
            ("nginx", "1.27.3", true),
          ]),
          apt(&[
            ("tailscale", "1.78.1", true),
            ("nginx", "1.26.2", true),
            ("linux-image", "6.2", false),
            ("linux-image", "6.1", false),
            ("libssl3", "3.0.15", false),
            ("docker-ce", "27.4.0", true),
          ]),
        ]);
        assert_eq!(looks[0], ["1-1 Started"]);
        assert_eq!(
          looks[1],
          [
            "1-2 ~ Updated docker-ce 27.3.1 → 27.4.0 (apt)",
            "1-2 − Removed htop 3.3.0 (apt)",
            "1-2 ~ Set back nginx 1.27.3 → 1.26.2 (apt)",
            "1-2 + Installed tailscale 1.78.1 (apt)",
            "1-2 other ~ Updated libssl3 3.0.14 → 3.0.15 (apt)",
            "1-2 other + Installed linux-image 6.2 (apt)",
          ]
        );
      }

      #[test]
      fn it_keeps_the_ports_of_two_protocols_apart_and_the_first_of_two_programs() {
        let port = |protocol, program: &str| Port::new(53, protocol, Reach::Any).with_program(Some(program.into()));
        let ports = |ports| Inventory::default().with_ports(Part::Read(ports));
        let udp = port(Protocol::Udp, "dnsmasq");
        let both = ports(vec![
          port(Protocol::Tcp, "dns"),
          port(Protocol::Tcp, "later"),
          udp.clone(),
        ]);
        let looks = follow([
          ports(vec![udp.clone()]),
          both.clone(),
          both,
          ports(vec![udp.clone()]),
          ports(vec![udp]),
        ]);
        assert_eq!(looks[2], ["1-2 + Port opened: 53/tcp, by dns"]);
        assert_eq!(looks[4], ["3-4 − Port closed: 53/tcp, was dns"]);
        assert_eq!([&looks[1..2], &looks[3..4]].concat().concat(), Vec::<String>::new());
      }

      #[test]
      fn it_keeps_what_was_there_when_a_look_failed() {
        let before = apt(&[("a", "1", true), ("b", "1", true)]);
        let after = apt(&[("a", "2", true), ("b", "1", true)]);
        for failure in [
          Part::Failed("locked".into()),
          Part::NoAccess("no".into()),
          Part::NotOffered,
        ] {
          let looks = follow([before.clone(), software(failure), Inventory::default(), after.clone()]);
          assert_eq!(looks[1..3].concat(), Vec::<String>::new());
          assert_eq!(looks[3], ["1-4 ~ Updated a 1 → 2 (apt)"]);
        }
      }

      #[test]
      fn it_marks_what_it_can_read_from_now_on() {
        let web = || Part::Read(vec![container("web", "nginx", "1")]);
        let both = || docker(web()).with_ports(Part::Read(vec![Port::new(22, Protocol::Tcp, Reach::Any)]));
        let looks = follow([docker(Part::NoAccess("no".into())), both(), both()]);
        assert_eq!(looks[1], [r#"2-2 Known(["Containers", "Ports"])"#]);
        assert_eq!(looks[2], Vec::<String>::new());
        let installed = follow([docker(Part::Missing), docker(web())]);
        assert_eq!(installed[1], ["1-2 + Container came: web, image nginx:1"]);
      }

      #[test]
      fn it_puts_the_looks_in_order_when_the_clock_went_back() {
        let (baseline, _) = Baseline::default().compare(&Look::new(500, apt(&[("a", "1", true)])));
        let (_, entries) = baseline.compare(&Look::new(100, apt(&[("a", "2", true)])));
        assert_eq!((entries[0].from(), entries[0].to()), (100, 500));
      }

      #[test]
      fn it_waits_for_a_second_look_at_a_port() {
        let (ssh, web) = ((22, Some("sshd")), (80, Some("nginx")));
        let looks = follow([
          open(&[ssh, (7000, None)]),
          open(&[ssh, web]),
          // One look that failed is no look.
          Inventory::default().with_ports(Part::Failed("no".into())),
          open(&[web, ssh]),
          open(&[ssh]),
          open(&[web, ssh]),
          open(&[ssh]),
          open(&[ssh]),
        ]);
        assert_eq!(looks[1..3].concat(), Vec::<String>::new());
        // Mako saw 7000 once alone, so it never counted as open.
        assert_eq!(looks[3], ["1-2 + Port opened: 80/tcp, by nginx"]);
        assert_eq!(looks[4..7].concat(), Vec::<String>::new());
        assert_eq!(looks[7], ["6-7 − Port closed: 80/tcp, was nginx"]);
      }
    }
  }

  mod is_older {
    use super::*;

    #[test]
    fn it_tells_up_from_down_where_it_can() {
      let up = [
        ("1.9", "1.10"),
        ("1.2", "1.2.1"),
        ("2.9", "1:1.0"),
        ("1.0", "0:2.0"),
        ("0:1.0", "2.0"),
        ("3.0.14-1~deb12u1", "3.0.15-1~deb12u1"),
        ("2026a", "2026b1"),
        ("20240101", "20250101"),
      ];
      for (old, new) in up {
        assert!(!is_older(new, old), "{old} {new}");
      }
      for (old, new) in [up[0], up[1], up[2], up[3], up[4], up[5], up[7]] {
        assert!(is_older(old, new), "{old} {new}");
      }
      assert!(!is_older("a1b2", "c3d4") && !is_older("1.0", "1.0rc1"));
    }
  }

  mod pairs {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_the_first_of_each_name_in_the_order_of_the_names() {
      let app = |(name, version): (&str, &str)| {
        Container::default()
          .with_name(name.into())
          .with_version(Some(version.into()))
      };
      let old = [("c", "1"), ("a", "1"), ("a", "2")].map(app);
      let new = [("b", "1"), ("a", "3"), ("a", "4")].map(app);
      assert_eq!(
        pairs(&old, &new, Container::name),
        [
          ("a", Some(&old[1]), Some(&new[1])),
          ("b", None, Some(&new[0])),
          ("c", Some(&old[0]), None),
        ]
      );
    }
  }
}
