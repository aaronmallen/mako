//! `facts.md`, which Mako alone writes.

use std::{
  collections::{BTreeMap, BTreeSet},
  io::{BufRead, Read},
};

use mako_model::{Container, Disk, Inventory, Package, Part, Port, Protocol, Reach, Source, size};
use ring::digest::{SHA256, digest};

use crate::{Problem, file::LARGEST};

const COMMENT: &str = "<!-- mako facts ";
const INTRODUCTION: &str = "Mako writes this file. Put your own words in `notes.md`.";
/// The most bytes in a line above the ID. Mako writes none that comes near.
const LONGEST_LINE: u64 = 64 * 1024;
pub const NAME: &str = "facts.md";
const NONE: &str = "None.";
const NOT_READ: &str = "Mako could not read this yet.";
const VERSION: u32 = 1;

/// The file, taken apart.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Facts {
  /// Names the docs of this host for good.
  pub id: String,
  /// Each heading and the text under it.
  pub parts: Vec<(String, String)>,
  pub title: String,
}

impl Facts {
  /// Reads a file that Mako wrote. A file that anyone else changed is no longer one.
  pub fn parse(text: &str) -> Result<Self, Problem> {
    let broken = || Problem::Broken(NAME.into());
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (version, id, sum) = comment(&text).ok_or_else(broken)?;
    if version > VERSION {
      return Err(Problem::Newer);
    }
    if sum != checksum(&text) {
      return Err(broken());
    }
    let mut facts = Self {
      id,
      parts: Vec::new(),
      title: String::new(),
    };
    for line in text.lines() {
      if let Some(heading) = line.strip_prefix("## ") {
        facts.parts.push((heading.trim().into(), String::new()));
      } else if let Some((_, part)) = facts.parts.last_mut() {
        part.push_str(line);
        part.push('\n');
      } else if let Some(title) = line.strip_prefix("# ") {
        title.trim().clone_into(&mut facts.title);
      }
    }
    for (_, part) in &mut facts.parts {
      *part = part.trim().to_owned();
    }
    Ok(facts)
  }

  pub fn part(&self, heading: &str) -> Option<&String> {
    self
      .parts
      .iter()
      .find(|(name, _)| name == heading)
      .map(|(_, part)| part)
  }

  /// Says whether the part had another text.
  pub fn set_part(&mut self, heading: &str, text: String) -> bool {
    match self.parts.iter_mut().find(|(name, _)| name == heading) {
      Some((_, part)) => std::mem::replace(part, text) != *part,
      None => {
        self.parts.push((heading.into(), text));
        true
      }
    }
  }

  /// The whole file.
  pub fn text(&self) -> String {
    let parts = self.parts.iter().map(|(name, part)| format!("\n## {name}\n\n{part}\n"));
    let parts: String = parts.collect();
    let (start, end) = (format!("# {}\n\n", self.title), format!("\n\n{INTRODUCTION}\n{parts}"));
    let sum = checksum(&format!("{start}{end}"));
    format!("{start}{COMMENT}{VERSION} docs={} sum={sum} -->{end}", self.id)
  }
}

/// Refuses the facts of a newer Mako. Like `id`, this reads no further than the comment.
pub fn check(file: impl BufRead) -> Result<(), Problem> {
  match first_comment(file)? {
    Some((version, ..)) if version > VERSION => Err(Problem::Newer),
    _ => Ok(()),
  }
}

/// The ID of the docs that a file belongs to, also when somebody changed the rest of it. This reads the file up to the
/// comment that has it and no further.
pub fn id(file: impl BufRead) -> Result<Option<String>, Problem> {
  Ok(first_comment(file)?.map(|(_, id, _)| id))
}

/// The text of each part, or nothing for a part that no look has read. Two Makos that see the same host get the same.
pub fn parts(inventory: Option<&Inventory>) -> [(&'static str, Option<String>); 4] {
  [
    ("Facts", inventory.and_then(facts)),
    ("Software", inventory.and_then(|host| software(host.software()))),
    ("Containers", inventory.and_then(containers)),
    ("Ports", inventory.and_then(|host| ports(host.ports()))),
  ]
}

/// Twelve digits that stand for a text, with every sign in it.
pub fn sum(text: &str) -> String {
  let sum = digest(&SHA256, text.as_bytes());
  sum.as_ref()[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What stands in for a part that no look has read.
pub fn unread() -> String {
  NOT_READ.into()
}

fn bullets(lines: impl IntoIterator<Item = String>) -> String {
  let lines: Vec<String> = lines.into_iter().map(|line| format!("- {}", clean(&line))).collect();
  if lines.is_empty() {
    NONE.into()
  } else {
    lines.join("\n")
  }
}

/// The sum of the letters and digits of a text. A formatter leaves those as they are.
fn checksum(text: &str) -> String {
  let text = text.lines().filter(|line| !line.starts_with(COMMENT));
  let text: String = text
    .flat_map(str::chars)
    .filter(|character| character.is_alphanumeric())
    .collect();
  sum(&text)
}

/// What a host says about itself, on one line.
fn clean(text: &str) -> String {
  text.replace(char::is_control, " ")
}

/// The version, the ID and the sum in the first comment.
fn comment(text: &str) -> Option<(u32, String, String)> {
  let line = text.lines().find_map(|line| line.trim().strip_prefix(COMMENT))?;
  let mut words = line.strip_suffix("-->")?.split_whitespace();
  let version = words.next()?.parse().ok()?;
  let mut value = |name: &str| words.next()?.strip_prefix(name).map(ToOwned::to_owned);
  let id = value("docs=").filter(|id| !id.is_empty())?;
  // A newer Mako may say something else here.
  Some((version, id, value("sum=").unwrap_or_default()))
}

fn containers(host: &Inventory) -> Option<String> {
  let running = host.containers().iter().flat_map(|source| source.items().read());
  let apps = host.apps().read();
  let is_known = is_known(host.containers()) || matches!(host.apps(), Part::Missing | Part::Read(_));
  let ports = |container: &Container| {
    let mut ports: Vec<(u16, Protocol)> = container
      .ports()
      .iter()
      .map(|port| (port.number(), port.protocol()))
      .collect();
    ports.sort_unstable();
    ports.dedup();
    let ports: Vec<String> = ports
      .iter()
      .map(|(number, protocol)| format!("{number}/{protocol}"))
      .collect();
    if ports.is_empty() {
      "no ports".into()
    } else {
      format!("ports {}", ports.join(", "))
    }
  };
  let container = |container: &Container| {
    let image = container.image_name().or_else(|| container.description().clone());
    let words = image.into_iter().chain(container.digest().clone());
    let words: Vec<String> = words.chain([ports(container)]).collect();
    format!("{}: {}", container.name(), words.join(", "))
  };
  let app = |app: &Container| {
    let version = app.version().iter().map(|version| format!("version {version}"));
    let words: Vec<String> = version.chain([ports(app)]).collect();
    format!("{}: {}", app.name(), words.join(", "))
  };
  let mut lines: Vec<String> = running.flatten().map(container).collect();
  lines.extend(apps.into_iter().flatten().map(app));
  lines.sort();
  is_known.then(|| bullets(lines))
}

fn facts(host: &Inventory) -> Option<String> {
  let facts = host.facts();
  let one = |name: &str, part: &Part<String>| part.read().map(|value| format!("{name}: {value}"));
  let list = |name: &str, values: Vec<String>| {
    let lines = values.into_iter().map(|value| format!("{name}: {value}"));
    lines.collect::<Vec<_>>()
  };
  let mut disks: Vec<String> = facts
    .disks()
    .read()
    .into_iter()
    .flatten()
    .map(Disk::to_string)
    .collect();
  disks.sort();
  let lines: Vec<String> = [
    one("System", facts.system()),
    one("Kernel", facts.kernel()),
    one("Computer", facts.computer()),
    one("CPU", facts.cpu()),
    facts.memory().read().map(|bytes| format!("Memory: {}", size(*bytes))),
  ]
  .into_iter()
  .flatten()
  .chain(list("Disk", disks))
  .chain(list("GPU", facts.gpus().read().cloned().unwrap_or_default()))
  .chain(list("Address", facts.addresses().read().cloned().unwrap_or_default()))
  .collect();
  (!lines.is_empty()).then(|| bullets(lines))
}

/// What `comment` gives of a file, without the rest of it.
fn first_comment(file: impl BufRead) -> Result<Option<(u32, String, String)>, Problem> {
  let mut file = file.take(LARGEST);
  let mut line = Vec::new();
  while file.by_ref().take(LONGEST_LINE + 1).read_until(b'\n', &mut line)? > 0 {
    if line.len() as u64 > LONGEST_LINE {
      return Err(Problem::TooLarge(NAME.into()));
    }
    match str::from_utf8(&line) {
      Ok(line) if line.trim().starts_with(COMMENT) => return Ok(comment(line)),
      Ok(_) => line.clear(),
      // It is no text.
      Err(_) => break,
    }
  }
  Ok(None)
}

fn is_known<T>(sources: &[Source<T>]) -> bool {
  let mut sources = sources.iter();
  sources.any(|source| matches!(source.items(), Part::Missing | Part::Read(_)))
}

fn ports(ports: &Part<Vec<Port>>) -> Option<String> {
  let mut ports = match ports {
    Part::Missing => Vec::new(),
    Part::Read(ports) => ports.clone(),
    Part::Failed(_) | Part::NoAccess(_) | Part::NotOffered => return None,
  };
  ports.sort_by_key(|port| (port.number(), port.protocol()));
  let lines = ports.iter().map(|port| {
    let reach = match port.reach() {
      Reach::Addresses(addresses) => addresses.join(", "),
      Reach::Any => "any address".into(),
      Reach::Local => "this host only".into(),
    };
    let program = port.program().as_deref().unwrap_or("program not known");
    format!("{port}: {program}, {reach}")
  });
  Some(bullets(lines))
}

fn software(sources: &[Source<Package>]) -> Option<String> {
  if !is_known(sources) {
    return None;
  }
  // The versions of each program from each source, for those that a person chose and for the others.
  let mut lists: [BTreeMap<(&str, &str), BTreeSet<&str>>; 2] = Default::default();
  let mut has_choice = false;
  for source in sources {
    let packages = source.items().read().into_iter().flatten();
    let mut chosen = BTreeSet::new();
    for package in packages.clone() {
      has_choice |= package.is_chosen().is_some();
      if package.is_chosen() == Some(true) {
        chosen.insert(package.name());
      }
    }
    for package in packages {
      let list = &mut lists[usize::from(!chosen.contains(package.name()))];
      let versions = list.entry((package.name(), source.name())).or_default();
      versions.extend(package.version().as_deref());
    }
  }
  let [chosen, others] = lists.map(|list| {
    let lines = list.into_iter().map(|((name, source), versions)| {
      let versions: Vec<&str> = versions.into_iter().collect();
      let versions = versions.join(", ");
      if versions.is_empty() {
        format!("{name} ({source})")
      } else {
        format!("{name} {versions} ({source})")
      }
    });
    bullets(lines)
  });
  Some(if has_choice {
    format!("Chosen by a person:\n\n{chosen}\n\nThe others:\n\n{others}")
  } else {
    others
  })
}

#[cfg(test)]
pub mod tests {
  use super::*;

  /// The rest of a file, which nobody may read.
  pub struct Rest;

  impl Read for Rest {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
      panic!("the comment was there already")
    }
  }

  /// The host of the sample on the page about the docs folder.
  pub fn sample() -> Inventory {
    let facts = mako_model::Facts::default()
      .with_addresses(Part::Read(vec!["192.0.2.31".into()]))
      .with_computer(Part::Read("Intel NUC11TNHi5".into()))
      .with_cpu(Part::Read("Intel Core i5-1135G7, 8 threads".into()))
      .with_disks(Part::Read(vec![Disk::new("Samsung SSD 980", Some(1_000_204_886_016))]))
      .with_gpus(Part::Missing)
      .with_kernel(Part::Read("6.12.6-amd64".into()))
      .with_memory(Part::Read(16 << 30))
      .with_system(Part::Read("Debian GNU/Linux 13 (trixie)".into()));
    let package = |name: &str, version: &str, is_chosen| Package::new(name, Some(version.into()), Some(is_chosen));
    let software = vec![
      package("tzdata", "2026b", false),
      package("docker-ce", "27.4.0", true),
      package("libssl3", "3.0.15", false),
      package("tailscale", "1.78.1", true),
    ];
    let port = |number, protocol| Port::new(number, protocol, Reach::Any);
    let containers = vec![
      Container::default()
        .with_name("watchtower".into())
        .with_image(Some("containrrr/watchtower".into()))
        .with_digest(Some("sha256:b07e2c5f19aa".into())),
      Container::default()
        .with_name("jellyfin".into())
        .with_image(Some("jellyfin/jellyfin".into()))
        .with_ports(vec![port(8096, Protocol::Tcp), port(7359, Protocol::Udp)])
        .with_version(Some("10.10.3".into())),
    ];
    Inventory::default()
      .with_containers(vec![Source::new("docker", Part::Read(containers))])
      .with_facts(facts)
      .with_ports(Part::Read(vec![
        Port::new(5432, Protocol::Tcp, Reach::Local),
        port(22, Protocol::Tcp).with_program(Some("sshd".into())),
      ]))
      .with_software(vec![
        Source::new("apt", Part::Read(software)),
        Source::new("flatpak", Part::Missing),
      ])
  }

  fn file(inventory: &Inventory) -> Facts {
    let parts = super::parts(Some(inventory)).into_iter();
    Facts {
      id: "5e0c41d29ab7".into(),
      parts: parts
        .map(|(name, part)| (name.to_owned(), part.unwrap_or_else(unread)))
        .collect(),
      title: "media-box".into(),
    }
  }

  mod check {
    use std::io::BufReader;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_no_further_than_the_comment() {
      let text = file(&sample()).text();
      for (text, expected) in [
        (text.replace("mako facts 1", "mako facts 2"), Err(Problem::Newer)),
        (text, Ok(())),
      ] {
        let head: String = text.split_inclusive('\n').take(3).collect();
        assert_eq!(check(BufReader::new(head.as_bytes().chain(Rest))), expected);
      }
      assert_eq!(check("Mine".as_bytes()), Ok(()));
    }
  }

  mod facts {
    use super::*;

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_what_a_formatter_left() {
        let facts = file(&sample());
        let text = facts.text();
        assert_eq!(Facts::parse(&text), Ok(facts.clone()));
        let formatted = text
          .replace("\n- ", "\n*   ")
          .replace("\n\n", "\n\n\n")
          .replace('\n', "\r\n");
        let read = Facts::parse(&format!("\u{feff}{formatted}")).unwrap();
        assert_eq!((&read.id, &read.title), (&facts.id, &facts.title));
        assert_eq!(id(formatted.as_bytes()).unwrap().as_deref(), Some("5e0c41d29ab7"));
      }

      #[test]
      fn it_refuses_what_a_person_or_a_newer_mako_wrote() {
        let text = file(&sample()).text();
        let broken = Err(Problem::Broken("facts.md".into()));
        assert_eq!(Facts::parse(&text.replace("16 GiB", "32 GiB")), broken);
        assert_eq!(Facts::parse(&text.replace("<!-- mako facts", "<!--")), broken);
        assert_eq!(Facts::parse("Mine"), broken);
        let newer = text.replace("mako facts 1", "mako facts 2").replace(" sum=", " other=");
        assert_eq!(Facts::parse(&newer), Err(Problem::Newer));
        assert_eq!(id(newer.as_bytes()).unwrap().as_deref(), Some("5e0c41d29ab7"));
      }
    }

    mod text {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_writes_the_sample_of_the_page() {
        let page = include_str!("../../../docs/docs-folder.md");
        let start = page.find("### `media-box/facts.md`").unwrap();
        let sample_text = page[start..].split("```").nth(1).unwrap();
        let sample_text = sample_text.strip_prefix("markdown\n").unwrap();
        assert_eq!(file(&sample()).text(), sample_text);
      }
    }
  }

  mod id {
    use std::io::BufReader;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_finds_a_comment_that_somebody_moved() {
      let text = file(&sample()).text();
      let line = text.lines().nth(2).unwrap();
      let moved = format!("{}\n\n{line}\n", text.replacen(line, "", 1));
      assert_eq!(id(moved.as_bytes()).unwrap().as_deref(), Some("5e0c41d29ab7"));
      assert_eq!(id("# media-box\n".as_bytes()).unwrap(), None);
    }

    #[test]
    fn it_gives_up_on_a_line_without_end() {
      let endless = BufReader::new(std::io::repeat(b'x'));
      assert_eq!(id(endless), Err(Problem::TooLarge("facts.md".into())));
      let text = file(&sample()).text();
      let longest = "x".repeat(LONGEST_LINE as usize - 1);
      assert_eq!(
        id(format!("{longest}\n{text}").as_bytes()).unwrap().as_deref(),
        Some("5e0c41d29ab7")
      );
    }

    #[test]
    fn it_reads_no_further_than_the_comment() {
      let text = file(&sample()).text();
      let head: String = text.split_inclusive('\n').take(3).collect();
      assert_eq!(
        id(BufReader::new(head.as_bytes().chain(Rest))).unwrap().as_deref(),
        Some("5e0c41d29ab7")
      );
    }
  }

  mod parts {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_the_same_words_whatever_the_order() {
      let host = sample();
      let turned = |ports: &Part<Vec<Port>>| Part::Read(ports.read().unwrap().iter().rev().cloned().collect());
      let other = host.clone().with_ports(turned(host.ports()));
      assert_eq!(super::super::parts(Some(&host)), super::super::parts(Some(&other)));
    }

    #[test]
    fn it_says_what_truenas_gives() {
      let app = Container::default()
        .with_name("immich".into())
        .with_ports(vec![Port::new(2283, Protocol::Tcp, Reach::Any)])
        .with_version(Some("1.123.0".into()));
      let virtual_machine = Container::default()
        .with_name("box".into())
        .with_description(Some("Debian\nfor tests".into()));
      let host = Inventory::default()
        .with_apps(Part::Read(vec![app]))
        .with_containers(vec![Source::new("truenas", Part::Read(vec![virtual_machine]))]);
      let [facts, software, containers, ports] = super::super::parts(Some(&host));
      assert_eq!((facts.1, software.1, ports.1), (None, None, None));
      assert_eq!(
        containers.1.as_deref(),
        Some("- box: Debian for tests, no ports\n- immich: version 1.123.0, ports 2283/tcp")
      );
    }

    #[test]
    fn it_tells_a_host_with_nothing_from_one_that_cannot_say() {
      let host = Inventory::default()
        .with_containers(vec![Source::new("docker", Part::NoAccess("not in the group".into()))])
        .with_ports(Part::Read(Vec::new()))
        .with_software(vec![Source::new(
          "dnf",
          Part::Read(vec![
            Package::new("kernel", Some("6.2".into()), None),
            Package::new("kernel", Some("6.1".into()), None),
            Package::new("own", None, None),
          ]),
        )]);
      let [facts, software, containers, ports] = super::super::parts(Some(&host));
      assert_eq!((facts.1, containers.1), (None, None));
      assert_eq!(ports.1.as_deref(), Some("None."));
      assert_eq!(software.1.as_deref(), Some("- kernel 6.1, 6.2 (dnf)\n- own (dnf)"));
    }
  }
}
