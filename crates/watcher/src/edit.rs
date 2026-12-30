use mako_model::{
  Destination, Edit, EditRefusal, Field, Header, Item, ItemEdit, ItemId, ListKind, Named, Outside, Rule, RuleHosts,
  Secret, Service, Setup, ShownItem, WatchedHost, check_name,
};

/// What came out of a change.
#[derive(Clone, Debug, PartialEq)]
pub struct Edited {
  /// The item that was added, replaced or removed.
  pub id: ItemId,
  pub setup: Setup,
}

/// Makes one change to a setup and gives back the new one. The whole change happens or none of it.
///
/// Two Makos can edit one setup. Each item has a version, so a change to one that moved on meanwhile is refused, and two
/// changes to two items both work.
pub fn edit(setup: &Setup, edit: Edit) -> Result<Edited, EditRefusal> {
  let mut setup = setup.clone();
  let id = match edit {
    Edit::Destination(edit) => edit_destination(&mut setup, edit)?,
    Edit::Outside(edit) => edit_outside(&mut setup.outside, edit)?,
    Edit::Rule(edit) => edit_rule(&mut setup, edit)?,
  };
  Ok(Edited {
    id,
    setup,
  })
}

/// The items that a rule names, each once. Only an item the rule already names may be absent.
pub(crate) fn known<T: Named>(
  ids: &[ItemId],
  items: &[Item<T>],
  previous: &[ItemId],
) -> Result<Vec<ItemId>, EditRefusal> {
  let mut known = Vec::new();
  for id in ids {
    if !previous.contains(id) && !items.iter().any(|item| item.id() == *id) {
      return Err(EditRefusal::Gone {
        id: *id,
        list: T::LIST,
      });
    }
    if !known.contains(id) {
      known.push(*id);
    }
  }
  Ok(known)
}

/// Puts the hosts of Mako in the place of those in a setup. A host that changed gets a new version, and a rule that named
/// a host that is gone names it no more.
pub fn with_hosts(setup: &Setup, hosts: &[Item<WatchedHost>], omitted: &[ItemId]) -> Setup {
  let mut setup = setup.clone();
  let old = std::mem::take(&mut setup.hosts);
  for host in hosts {
    let before = old.iter().find(|item| item.id() == host.id());
    setup.hosts.push(match before {
      Some(before) if before.value() == host.value() => before.clone(),
      Some(before) => before.changed(host.value().clone()),
      None => Item::new(host.id(), host.value().clone()),
    });
  }
  // A host may have left the watch long before it left the settings.
  for item in &mut setup.rules {
    let rule = item.value();
    let RuleHosts::Some(ids) = rule.hosts() else { continue };
    let mut kept = ids.clone();
    kept.retain(|id| omitted.contains(id) || hosts.iter().any(|host| host.id() == *id));
    if kept != *ids {
      *item = item.changed(Rule::new(
        rule.name(),
        rule.condition(),
        RuleHosts::Some(kept),
        rule.destinations().clone(),
        rule.starter(),
      ));
    }
  }
  setup
}

/// Finds an item that is still at the version that the user saw.
fn at_version<T>(
  list: &[Item<T>],
  id: ItemId,
  version: u64,
  show: impl Fn(&Item<T>) -> ShownItem,
) -> Result<&Item<T>, EditRefusal> {
  match list.iter().find(|item| item.id() == id) {
    Some(item) if item.version() == version => Ok(item),
    other => Err(EditRefusal::Moved(other.map(show))),
  }
}

fn edit_destination(setup: &mut Setup, edit: ItemEdit<Destination>) -> Result<ItemId, EditRefusal> {
  let show = |item: &Item<Destination>| ShownItem::Destination(item.map(Destination::shown));
  if let ItemEdit::Replace {
    id,
    version: 0,
    ..
  } = &edit
    && let Some(item) = setup.shown().item(*id)
  {
    return Err(EditRefusal::Moved(Some(item)));
  }
  let list = &mut setup.destinations;
  let (id, value) = match edit {
    ItemEdit::Add(value) => (None, value.checked().map_err(EditRefusal::Check)?),
    ItemEdit::Replace {
      id,
      value,
      version: 0,
    } => (Some(id), value.checked().map_err(EditRefusal::Check)?),
    ItemEdit::Remove {
      id,
      rules,
      version,
    } => {
      at_version(list, id, version, show)?;
      leave_rules(&mut setup.rules, id, ListKind::Destinations, &rules)?;
      list.retain(|item| item.id() != id);
      return Ok(id);
    }
    ItemEdit::Replace {
      id,
      value,
      version,
    } => {
      let old = at_version(list, id, version, show)?;
      let value = value.checked().map_err(EditRefusal::Check)?;
      let service = keep_service_secrets(value.service().clone(), old.value().service())?;
      (Some(id), Destination::new(value.name(), service))
    }
  };
  value.check_secrets().map_err(EditRefusal::Check)?;
  put(list, id, value)
}

/// The outside address gets a new ID each time that it is set, so that a change to the one before does not hit it.
fn edit_outside(outside: &mut Option<Item<Outside>>, edit: ItemEdit<Outside>) -> Result<ItemId, EditRefusal> {
  let show = |item: &Item<Outside>| ShownItem::Outside(item.map(Outside::shown));
  let item = match edit {
    ItemEdit::Add(value) => {
      if let Some(item) = outside {
        return Err(EditRefusal::Moved(Some(show(item))));
      }
      Item::new(new_id(), value.checked().map_err(EditRefusal::Check)?)
    }
    ItemEdit::Remove {
      id,
      version,
      ..
    } => {
      at_version(outside.as_slice(), id, version, show)?;
      *outside = None;
      return Ok(id);
    }
    ItemEdit::Replace {
      id,
      value,
      version,
    } => at_version(outside.as_slice(), id, version, show)?.changed(value.checked().map_err(EditRefusal::Check)?),
  };
  let id = item.id();
  *outside = Some(item);
  Ok(id)
}

fn edit_rule(setup: &mut Setup, edit: ItemEdit<Rule>) -> Result<ItemId, EditRefusal> {
  let show = |item: &Item<Rule>| ShownItem::Rule(item.clone());
  let (id, value, previous) = match edit {
    ItemEdit::Add(value) => (None, value, None),
    ItemEdit::Remove {
      id,
      version,
      ..
    } => {
      at_version(&setup.rules, id, version, show)?;
      setup.rules.retain(|item| item.id() != id);
      return Ok(id);
    }
    ItemEdit::Replace {
      id,
      value,
      version,
    } => {
      let old = at_version(&setup.rules, id, version, show)?;
      (Some(id), value, Some(old.value()))
    }
  };
  value.check().map_err(EditRefusal::Check)?;
  // This comes before the name, since a starter rule that is there already has the same name most of the time.
  value.check_starter(id, &setup.rules).map_err(EditRefusal::Check)?;
  let kept = match previous.map(Rule::hosts) {
    Some(RuleHosts::Some(ids)) => ids.as_slice(),
    _ => &[],
  };
  let hosts = match value.hosts() {
    RuleHosts::Every => RuleHosts::Every,
    RuleHosts::Some(ids) => RuleHosts::Some(known(ids, &setup.hosts, kept)?),
  };
  let destinations = known(
    value.destinations(),
    &setup.destinations,
    previous.map_or(&[][..], |rule| rule.destinations().as_slice()),
  )?;
  let value = Rule::new(value.name(), value.condition(), hosts, destinations, value.starter());
  put(&mut setup.rules, id, value)
}

fn is_same_address(new: Option<&Secret>, old: Option<&Secret>) -> bool {
  new.is_none() || new == old
}

/// Takes over the saved secrets of a destination, which may only go where they went before.
fn keep_service_secrets(service: Service, old: &Service) -> Result<Service, EditRefusal> {
  Ok(match (service, old) {
    (
      Service::Discord {
        address,
      },
      Service::Discord {
        address: old,
      },
    ) => Service::Discord {
      address: address.or_else(|| old.clone()),
    },
    (
      Service::PagerDuty {
        key: None,
        region,
      },
      Service::PagerDuty {
        key,
        region: old,
      },
    ) => {
      if region != *old {
        return Err(EditRefusal::SecretAgain(Field::Key));
      }
      Service::PagerDuty {
        key: key.clone(),
        region,
      }
    }
    (
      Service::Sentry {
        dsn,
      },
      Service::Sentry {
        dsn: old,
      },
    ) => Service::Sentry {
      dsn: dsn.or_else(|| old.clone()),
    },
    (
      Service::Webhook {
        address,
        header,
      },
      Service::Webhook {
        address: old_address,
        header: old_header,
      },
    ) => {
      let is_same_place = is_same_address(address.as_ref(), old_address.as_ref());
      let header = match (header, old_header) {
        (
          Some(Header {
            name,
            value: None,
          }),
          Some(old),
        ) => {
          if !is_same_place || !name.eq_ignore_ascii_case(&old.name) {
            return Err(EditRefusal::SecretAgain(Field::HeaderValue));
          }
          Some(Header {
            name,
            value: old.value.clone(),
          })
        }
        (header, _) => header,
      };
      Service::Webhook {
        address: address.or_else(|| old_address.clone()),
        header,
      }
    }
    (service, _) => service,
  })
}

/// Takes an item out of each rule that names it. A rule stays when nothing is left in it. The user has to have seen all
/// of these rules.
fn leave_rules(rules: &mut [Item<Rule>], id: ItemId, list: ListKind, seen: &[ItemId]) -> Result<(), EditRefusal> {
  let names = |rule: &Rule| match (list, rule.hosts()) {
    (ListKind::Destinations, _) => rule.destinations().contains(&id),
    (ListKind::Hosts, RuleHosts::Some(hosts)) => hosts.contains(&id),
    _ => false,
  };
  if rules
    .iter()
    .any(|rule| names(rule.value()) && !seen.contains(&rule.id()))
  {
    let now = rules.iter().filter(|rule| names(rule.value())).cloned().collect();
    return Err(EditRefusal::StillUsed(now));
  }
  let without = |ids: &[ItemId]| ids.iter().copied().filter(|other| *other != id).collect::<Vec<_>>();
  for item in rules.iter_mut().filter(|rule| names(rule.value())) {
    let rule = item.value();
    let hosts = match rule.hosts() {
      RuleHosts::Every => RuleHosts::Every,
      RuleHosts::Some(hosts) => RuleHosts::Some(without(hosts)),
    };
    let destinations = without(rule.destinations());
    *item = item.changed(Rule::new(
      rule.name(),
      rule.condition(),
      hosts,
      destinations,
      rule.starter(),
    ));
  }
  Ok(())
}

fn new_id() -> ItemId {
  ItemId::random().expect("the system gives random numbers")
}

/// Puts a checked value into a list, as a new item or in the place of one.
fn put<T: Clone + Named>(list: &mut Vec<Item<T>>, id: Option<ItemId>, value: T) -> Result<ItemId, EditRefusal> {
  let old = id.filter(|id| list.iter().any(|item| item.id() == *id));
  check_name(&value, old, list).map_err(EditRefusal::Check)?;
  if let Some(item) = id.and_then(|id| list.iter_mut().find(|item| item.id() == id)) {
    *item = item.changed(value);
    return Ok(item.id());
  }
  let id = id.unwrap_or_else(new_id);
  list.push(Item::new(id, value));
  Ok(id)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod edit {
    use mako_model::{CheckError, Condition, HostSource, Problem, Region, Starter};
    use pretty_assertions::assert_eq;

    use super::{super::edit as change, *};

    const DISCORD: &str = "https://discord.com/api/webhooks/1/abc";

    /// A setup that Makos edit one after another.
    #[derive(Default)]
    struct Lab(Setup);

    impl Lab {
      fn add_destination(&mut self, name: &str, service: Service) -> ItemId {
        self.ok(Edit::Destination(ItemEdit::Add(Destination::new(name, service))))
      }

      fn add_host(&mut self, name: &str) -> ItemId {
        let id = ItemId::random().unwrap();
        let mut hosts = self.0.hosts.clone();
        hosts.push(Item::new(id, agent(name)));
        self.0 = with_hosts(&self.0, &hosts, &[]);
        id
      }

      fn add_rule(&mut self, name: &str, hosts: RuleHosts, destinations: Vec<ItemId>) -> ItemId {
        self.ok(Edit::Rule(ItemEdit::Add(rule(name, hosts, destinations))))
      }

      /// Makes a change that has to work.
      fn ok(&mut self, edit: Edit) -> ItemId {
        let edited = change(&self.0, edit).unwrap();
        self.0 = edited.setup;
        assert_eq!(self.0.clone().checked().as_ref(), Ok(&self.0));
        edited.id
      }

      /// Tries a change that has to fail.
      fn refused(&self, edit: Edit) -> EditRefusal {
        change(&self.0, edit).unwrap_err()
      }

      fn service(&self, id: ItemId) -> &Service {
        let item = self.0.destinations.iter().find(|item| item.id() == id).unwrap();
        item.value().service()
      }
    }

    fn agent(name: &str) -> WatchedHost {
      WatchedHost::new(name, "box.lan", HostSource::Agent)
    }

    fn check(field: Field, problem: Problem) -> EditRefusal {
      EditRefusal::Check(CheckError::new(field, problem))
    }

    fn discord(address: Option<&str>) -> Service {
      Service::Discord {
        address: address.map(Secret::new),
      }
    }

    fn outside(address: &str) -> Outside {
      Outside {
        address: Secret::new(address),
      }
    }

    fn remove<T>(id: ItemId, version: u64, rules: &[ItemId]) -> ItemEdit<T> {
      ItemEdit::Remove {
        id,
        rules: rules.to_vec(),
        version,
      }
    }

    fn replace<T>(id: ItemId, version: u64, value: T) -> ItemEdit<T> {
      ItemEdit::Replace {
        id,
        value,
        version,
      }
    }

    fn rule(name: &str, hosts: RuleHosts, destinations: Vec<ItemId>) -> Rule {
      let condition = Condition::HostDown {
        minutes: 5,
      };
      Rule::new(name, condition, hosts, destinations, None)
    }

    fn webhook(address: Option<&str>, header: Option<(&str, Option<&str>)>) -> Service {
      Service::Webhook {
        address: address.map(Secret::new),
        header: header.map(|(name, value)| Header {
          name: name.into(),
          value: value.map(Secret::new),
        }),
      }
    }

    #[test]
    fn it_adds_a_destination_at_version_zero_only_under_a_free_id() {
      let mut lab = Lab::default();
      let fill = |id, name: &str, address| Edit::Destination(replace(id, 0, Destination::new(name, discord(address))));
      let host = lab.add_host("nas");
      let place = new_id();
      assert!(matches!(
        lab.refused(fill(host, "Home", Some(DISCORD))),
        EditRefusal::Moved(Some(ShownItem::Host(_)))
      ));
      assert!(matches!(lab.refused(fill(place, "Home", None)), EditRefusal::Check(_)));
      assert_eq!(lab.ok(fill(place, "Home", Some(DISCORD))), place);
      assert_eq!(lab.0.destinations[0].version(), 1);
      assert!(matches!(
        lab.refused(fill(place, "Other", Some(DISCORD))),
        EditRefusal::Moved(Some(ShownItem::Destination(_)))
      ));
      assert!(matches!(
        lab.refused(fill(new_id(), "home", Some(DISCORD))),
        EditRefusal::Check(_)
      ));
      for n in 1..ListKind::Destinations.most() {
        lab.add_destination(&n.to_string(), discord(Some(DISCORD)));
      }
      assert!(matches!(
        lab.refused(fill(new_id(), "Other", Some(DISCORD))),
        EditRefusal::Check(_)
      ));
    }

    #[test]
    fn it_adds_a_starter_rule_once() {
      let mut lab = Lab::default();
      let starter = |name: &str| {
        let condition = Condition::HostDown {
          minutes: 5,
        };
        Rule::new(name, condition, RuleHosts::Every, Vec::new(), Some(Starter::HostDown))
      };
      let id = lab.ok(Edit::Rule(ItemEdit::Add(starter("Host down"))));
      let there = check(Field::Starter, Problem::Taken);
      assert_eq!(lab.refused(Edit::Rule(ItemEdit::Add(starter("Host down")))), there);
      lab.ok(Edit::Rule(replace(id, 1, starter("Gone"))));
      assert_eq!(lab.refused(Edit::Rule(ItemEdit::Add(starter("Host down")))), there);
      let taken = rule("gone", RuleHosts::Every, Vec::new());
      assert_eq!(
        lab.refused(Edit::Rule(ItemEdit::Add(taken))),
        check(Field::Name, Problem::Taken)
      );
    }

    #[test]
    fn it_keeps_a_missing_destination_only_on_rules_that_name_it() {
      let mut lab = Lab::default();
      let place = new_id();
      let ids = [new_id(), new_id()];
      for (n, id) in ids.into_iter().enumerate() {
        lab
          .0
          .rules
          .push(Item::new(id, rule(&n.to_string(), RuleHosts::Every, vec![place])));
      }
      let changed = rule("Changed", RuleHosts::Every, vec![place]);
      assert!(matches!(
        lab.refused(Edit::Rule(ItemEdit::Add(changed.clone()))),
        EditRefusal::Gone { .. }
      ));
      lab.ok(Edit::Rule(replace(ids[0], 1, changed)));
      assert_eq!(lab.0.rules[0].value().destinations(), &[place]);
      for item in lab.0.rules.clone() {
        let value = rule(item.value().name(), RuleHosts::Every, Vec::new());
        lab.ok(Edit::Rule(replace(item.id(), item.version(), value)));
      }
      assert!(lab.0.rules.iter().all(|item| item.value().destinations().is_empty()));
    }

    #[test]
    fn it_keeps_the_secrets_of_a_destination_only_for_the_same_place() {
      let mut lab = Lab::default();
      let place = |service| Destination::new("place", service);
      let key = "0".repeat(32);
      let pager = |key: Option<&str>, region| Service::PagerDuty {
        key: key.map(Secret::new),
        region,
      };
      let id = lab.add_destination("pager", pager(Some(&key), Region::Us));
      lab.ok(Edit::Destination(replace(id, 1, place(pager(None, Region::Us)))));
      assert_eq!(*lab.service(id), pager(Some(&key), Region::Us));
      let refusal = lab.refused(Edit::Destination(replace(id, 2, place(pager(None, Region::Eu)))));
      assert_eq!(refusal, EditRefusal::SecretAgain(Field::Key));

      let id = lab.add_destination(
        "hook",
        webhook(Some("https://box.lan/a"), Some(("Token", Some("0000")))),
      );
      let full = lab.service(id).clone();
      let hook = |service| Destination::new("hook", service);
      let same = [
        webhook(None, Some(("Token", None))),
        webhook(Some("https://box.lan/a"), Some(("Token", None))),
      ];
      for (version, service) in (1..).zip(same) {
        lab.ok(Edit::Destination(replace(id, version, hook(service))));
        assert_eq!(*lab.service(id), full);
      }
      for service in [
        webhook(Some("https://box.lan/b"), Some(("Token", None))),
        webhook(None, Some(("Other", None))),
      ] {
        let refusal = lab.refused(Edit::Destination(replace(id, 3, hook(service))));
        assert_eq!(refusal, EditRefusal::SecretAgain(Field::HeaderValue));
      }
      // The header goes away, and does not come back by its name alone.
      lab.ok(Edit::Destination(replace(id, 3, hook(webhook(None, None)))));
      assert_eq!(*lab.service(id), webhook(Some("https://box.lan/a"), None));
      let refusal = lab.refused(Edit::Destination(replace(
        id,
        4,
        hook(webhook(None, Some(("Token", None)))),
      )));
      assert_eq!(refusal, check(Field::HeaderValue, Problem::Missing));
      // Another service starts with nothing.
      let refusal = lab.refused(Edit::Destination(replace(id, 4, hook(discord(None)))));
      assert_eq!(refusal, check(Field::Address, Problem::Missing));
    }

    #[test]
    fn it_lets_only_the_first_of_two_change_an_item() {
      let mut lab = Lab::default();
      let place = |name| Destination::new(name, discord(Some(DISCORD)));
      let id = lab.add_destination("one", discord(Some(DISCORD)));
      lab.ok(Edit::Destination(replace(id, 1, place("two"))));
      let now = lab.0.destinations[0].map(Destination::shown);
      assert_eq!(now.version(), 2);
      let moved = EditRefusal::Moved(Some(ShownItem::Destination(now)));
      assert_eq!(lab.refused(Edit::Destination(replace(id, 1, place("three")))), moved);
      assert_eq!(lab.refused(Edit::Destination(remove(id, 1, &[]))), moved);
      lab.ok(Edit::Destination(remove(id, 2, &[])));
      assert_eq!(
        lab.refused(Edit::Destination(replace(id, 2, place("three")))),
        EditRefusal::Moved(None)
      );
      assert_eq!(
        lab.refused(Edit::Destination(remove(id, 2, &[]))),
        EditRefusal::Moved(None)
      );
    }

    #[test]
    fn it_lets_two_change_different_items_in_any_order() {
      let mut lab = Lab::default();
      let place = |name| Destination::new(name, discord(Some(DISCORD)));
      let (one, two) = (
        lab.add_destination("one", discord(Some(DISCORD))),
        lab.add_destination("two", discord(Some(DISCORD))),
      );
      let edits = [
        Edit::Destination(replace(one, 1, place("uno"))),
        Edit::Destination(replace(two, 1, place("due"))),
      ];
      let start = lab.0;
      let after = |order: [usize; 2]| {
        let mut lab = Lab(start.clone());
        for at in order {
          lab.ok(edits[at].clone());
        }
        lab.0
      };
      assert_eq!(after([0, 1]), after([1, 0]));
      let names: Vec<String> = after([0, 1])
        .destinations
        .iter()
        .map(|item| item.value().name().clone())
        .collect();
      assert_eq!(names, ["uno", "due"]);
    }

    #[test]
    fn it_names_the_field_that_is_wrong() {
      let mut lab = Lab::default();
      lab.add_destination("one", discord(Some(DISCORD)));
      let missing = |field| check(field, Problem::Missing);
      let place = |name| Destination::new(name, discord(Some(DISCORD)));
      assert_eq!(
        lab.refused(Edit::Destination(ItemEdit::Add(place("ONE")))),
        check(Field::Name, Problem::Taken)
      );
      assert_eq!(
        lab.refused(Edit::Destination(ItemEdit::Add(place(" ")))),
        missing(Field::Name)
      );
      let place = Destination::new("place", discord(None));
      assert_eq!(
        lab.refused(Edit::Destination(ItemEdit::Add(place))),
        missing(Field::Address)
      );
      let place = Destination::new("place", discord(Some("https://example.com")));
      let refusal = lab.refused(Edit::Destination(ItemEdit::Add(place)));
      assert_eq!(refusal, check(Field::Address, Problem::NotDiscord));
    }

    #[test]
    fn it_refuses_a_rule_that_names_what_is_gone() {
      let mut lab = Lab::default();
      let host = lab.add_host("one");
      let place = lab.add_destination("place", discord(Some(DISCORD)));
      let id = lab.add_rule("rule", RuleHosts::Some(vec![host, host]), vec![place, place]);
      assert_eq!(*lab.0.rules[0].value().hosts(), RuleHosts::Some(vec![host]));
      assert_eq!(*lab.0.rules[0].value().destinations(), [place]);
      lab.0 = with_hosts(&lab.0, &[], &[]);
      let edit = Edit::Rule(ItemEdit::Add(rule("other", RuleHosts::Some(vec![host]), vec![])));
      assert_eq!(
        lab.refused(edit),
        EditRefusal::Gone {
          id: host,
          list: ListKind::Hosts
        }
      );
      lab.ok(Edit::Destination(remove(place, 1, &[id])));
      let edit = Edit::Rule(ItemEdit::Add(rule("other", RuleHosts::Every, vec![place])));
      assert_eq!(
        lab.refused(edit),
        EditRefusal::Gone {
          id: place,
          list: ListKind::Destinations
        }
      );
    }

    #[test]
    fn it_takes_one_outside_address_at_a_time() {
      let mut lab = Lab::default();
      let first = lab.ok(Edit::Outside(ItemEdit::Add(outside("https://one.example/ping?key=1"))));
      let refusal = lab.refused(Edit::Outside(ItemEdit::Add(outside("https://two.example"))));
      assert!(matches!(&refusal, EditRefusal::Moved(Some(ShownItem::Outside(item))) if item.id() == first));
      assert!(!format!("{refusal:?}").contains("key=1"));
      lab.ok(Edit::Outside(replace(first, 1, outside("https://three.example"))));
      lab.ok(Edit::Outside(remove(first, 2, &[])));
      let second = lab.ok(Edit::Outside(ItemEdit::Add(outside("https://four.example"))));
      let refusal = lab.refused(Edit::Outside(replace(first, 1, outside("https://five.example"))));
      assert!(matches!(refusal, EditRefusal::Moved(None)));
      assert_ne!(first, second);
      assert_eq!(
        lab.refused(Edit::Outside(replace(second, 1, outside("ftp://six.example")))),
        check(Field::Address, Problem::NotWeb)
      );
    }

    #[test]
    fn it_takes_what_is_removed_out_of_the_rules_that_the_user_saw() {
      let mut lab = Lab::default();
      let (one, two) = (lab.add_host("one"), lab.add_host("two"));
      let place = lab.add_destination("place", discord(Some(DISCORD)));
      let first = lab.add_rule("first", RuleHosts::Some(vec![one]), vec![place]);
      let every = lab.add_rule("every", RuleHosts::Every, vec![place]);
      // Another Mako adds a rule with that destination meanwhile.
      let second = lab.add_rule("second", RuleHosts::Some(vec![one, two]), vec![place]);
      let now = lab.0.rules.clone();
      let before = lab.0.clone();
      assert_eq!(
        lab.refused(Edit::Destination(remove(place, 1, &[first, every]))),
        EditRefusal::StillUsed(now)
      );
      assert_eq!(lab.0, before);
      lab.ok(Edit::Destination(remove(place, 1, &[first, every, second])));
      let state = |lab: &Lab| -> Vec<(u64, RuleHosts, usize)> {
        let rules = lab.0.rules.iter();
        rules
          .map(|item| {
            (
              item.version(),
              item.value().hosts().clone(),
              item.value().destinations().len(),
            )
          })
          .collect()
      };
      assert_eq!(
        state(&lab),
        [
          (2, RuleHosts::Some(vec![one]), 0),
          (2, RuleHosts::Every, 0),
          (2, RuleHosts::Some(vec![one, two]), 0),
        ]
      );
      // The other Mako still has the rule from before.
      let late = Edit::Rule(replace(first, 1, rule("first", RuleHosts::Every, vec![])));
      assert!(matches!(lab.refused(late), EditRefusal::Moved(Some(_))));
    }
  }

  mod with_hosts {
    use mako_model::{Condition, HostSource};
    use pretty_assertions::assert_eq;

    use super::*;

    fn hosts(names: &[(u8, &str)]) -> Vec<Item<WatchedHost>> {
      let host = |(number, name): &(u8, &str)| {
        let id = format!("{number:016x}").try_into().unwrap();
        Item::new(id, WatchedHost::new(name, "box.lan", HostSource::Agent))
      };
      names.iter().map(host).collect()
    }

    #[test]
    fn it_changes_the_version_of_a_changed_host_alone() {
      let setup = with_hosts(&Setup::default(), &hosts(&[(1, "one"), (2, "two")]), &[]);
      let setup = with_hosts(&setup, &hosts(&[(1, "uno"), (2, "two")]), &[]);
      let state: Vec<_> = setup
        .hosts
        .iter()
        .map(|item| (item.value().name().as_str(), item.version()))
        .collect();
      assert_eq!(state, [("uno", 2), ("two", 1)]);
    }

    #[test]
    fn it_takes_a_gone_host_out_of_each_rule() {
      let both = hosts(&[(1, "one"), (2, "two")]);
      let mut setup = with_hosts(&Setup::default(), &both, &[]);
      let condition = Condition::HostDown {
        minutes: 5,
      };
      let some = RuleHosts::Some(both.iter().map(Item::id).collect());
      for (number, hosts) in [(1_u8, some), (2, RuleHosts::Every)] {
        let rule = Rule::new(&number.to_string(), condition, hosts, Vec::new(), None);
        setup
          .rules
          .push(Item::new(format!("{number:016x}").try_into().unwrap(), rule));
      }
      let setup = with_hosts(&setup, &both[1..], &[]);
      let rules: Vec<_> = setup
        .rules
        .iter()
        .map(|item| (item.value().hosts().clone(), item.version()))
        .collect();
      assert_eq!(rules, [(RuleHosts::Some(vec![both[1].id()]), 2), (RuleHosts::Every, 1)]);
    }
  }
}
