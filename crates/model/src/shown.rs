use crate::{Inventory, Part, Port, Protocol, Source, baseline::STARTERS};

impl Inventory {
  /// What the docs say about a host after this look. A part that this look could not read keeps what the docs said, and
  /// a port comes and goes only once two looks in a row agree, as in the change log. `before` holds the ports of the last
  /// look that could read them.
  #[must_use]
  pub fn shown_after(&self, before: &[Port], shown: Option<&Self>) -> Self {
    let Some(shown) = shown else {
      return self.clone();
    };
    let (facts, old) = (self.facts(), shown.facts());
    let facts = facts
      .clone()
      .with_addresses(kept(facts.addresses(), Some(old.addresses())))
      .with_computer(kept(facts.computer(), Some(old.computer())))
      .with_cpu(kept(facts.cpu(), Some(old.cpu())))
      .with_disks(kept(facts.disks(), Some(old.disks())))
      .with_gpus(kept(facts.gpus(), Some(old.gpus())))
      .with_kernel(kept(facts.kernel(), Some(old.kernel())))
      .with_memory(kept(facts.memory(), Some(old.memory())))
      .with_system(kept(facts.system(), Some(old.system())));
    self
      .clone()
      .with_apps(kept(self.apps(), Some(shown.apps())))
      .with_containers(kept_sources(self.containers(), shown.containers()))
      .with_facts(facts)
      .with_ports(ports(self.ports(), before, shown.ports()))
      .with_software(kept_sources(self.software(), shown.software()))
  }
}

fn key(port: &Port) -> (u16, Protocol) {
  (port.number(), port.protocol())
}

fn kept<T: Clone>(new: &Part<T>, old: Option<&Part<T>>) -> Part<T> {
  match (new, old) {
    (Part::Failed(_) | Part::NoAccess(_), Some(old @ (Part::Missing | Part::Read(_)))) => old.clone(),
    _ => new.clone(),
  }
}

fn kept_sources<T: Clone>(new: &[Source<T>], old: &[Source<T>]) -> Vec<Source<T>> {
  let sources = new.iter().map(|source| {
    let old = old.iter().find(|old| old.name() == source.name());
    Source::new(source.name(), kept(source.items(), old.map(Source::items)))
  });
  sources.collect()
}

fn ports(new: &Part<Vec<Port>>, before: &[Port], shown: &Part<Vec<Port>>) -> Part<Vec<Port>> {
  let (Part::Read(new), Part::Read(shown)) = (new, shown) else {
    return kept(new, Some(shown));
  };
  let find = |ports: &[Port], wanted: &Port| ports.iter().find(|port| key(port) == key(wanted)).cloned();
  let open = new.iter().filter_map(|port| {
    let Some(old) = find(shown, port) else {
      return find(before, port).map(|_| port.clone());
    };
    // The last program that anyone saw there, and not the one that only holds the port for it.
    let program = port.program().clone().filter(|name| !STARTERS.contains(&name.as_str()));
    let program = program
      .or_else(|| old.program().clone())
      .or_else(|| port.program().clone());
    Some(port.clone().with_program(program))
  });
  let closing = shown
    .iter()
    .filter(|port| find(new, port).is_none() && find(before, port).is_some());
  let mut ports: Vec<Port> = open.chain(closing.cloned()).collect();
  ports.sort_by_key(key);
  Part::Read(ports)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod inventory {
    use super::*;

    mod shown_after {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Facts, Package, Reach};

      fn open(ports: &[(u16, &str)]) -> Inventory {
        let ports = ports.iter().map(|(number, program)| {
          let program = Some((*program).to_owned()).filter(|program| !program.is_empty());
          Port::new(*number, Protocol::Tcp, Reach::Any).with_program(program)
        });
        Inventory::default().with_ports(Part::Read(ports.collect()))
      }

      #[test]
      fn it_keeps_what_a_look_could_not_read() {
        let software = |items| vec![Source::new("apt", items), Source::new("flatpak", Part::Missing)];
        let packages = Part::Read(vec![Package::new("htop", None, None)]);
        let facts = Facts::default().with_kernel(Part::Read("6.1".into()));
        let first = Inventory::default().with_facts(facts).with_software(software(packages));
        let failed = Inventory::default()
          .with_facts(Facts::default().with_kernel(Part::Failed("no".into())))
          .with_software(software(Part::Failed("busy".into())));
        assert_eq!(failed.shown_after(&[], Some(&first)), first);
        assert_eq!(failed.shown_after(&[], None), failed);
      }

      #[test]
      fn it_waits_for_a_second_look_at_a_port() {
        // One look that failed is no look.
        let failed = || Inventory::default().with_ports(Part::Failed("no".into()));
        let looks = [
          open(&[(22, "sshd")]),
          open(&[(22, "systemd"), (4000, "")]),
          open(&[(22, ""), (5000, "")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          failed(),
          open(&[]),
          open(&[]),
          open(&[(6000, "")]),
          failed(),
          open(&[(6000, "")]),
        ];
        let expected = [
          open(&[(22, "sshd")]),
          open(&[(22, "sshd")]),
          open(&[(22, "sshd")]),
          open(&[(22, "sshd"), (5000, "web")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          open(&[]),
          open(&[]),
          open(&[]),
          open(&[(6000, "")]),
        ];
        let (mut before, mut shown) = (Vec::new(), None);
        for (look, expected) in looks.iter().zip(expected) {
          shown = Some(look.shown_after(&before, shown.as_ref()));
          assert_eq!(shown.as_ref(), Some(&expected));
          if let Part::Read(ports) = look.ports() {
            before.clone_from(ports);
          }
        }
      }
    }
  }
}
