use mako_model::{
  Destination, Edit, EditRefusal, Field, Header, HostSource, Item, ItemEdit, ItemId, ListKind, Named, Outside, Rule,
  RuleHosts, Secret, Service, Setup, ShownItem, WatchedHost, check_name,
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
    Edit::Host(edit) => edit_host(&mut setup, edit)?,
    Edit::Outside(edit) => edit_outside(&mut setup.outside, edit)?,
    Edit::Rule(edit) => edit_rule(&mut setup, edit)?,
  };
  Ok(Edited {
    id,
    setup,
  })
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
  let list = &mut setup.destinations;
  let (id, value) = match edit {
    ItemEdit::Add(value) => (None, value.checked().map_err(EditRefusal::Check)?),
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

fn edit_host(setup: &mut Setup, edit: ItemEdit<WatchedHost>) -> Result<ItemId, EditRefusal> {
  let show = |item: &Item<WatchedHost>| ShownItem::Host(item.map(WatchedHost::shown));
  let list = &mut setup.hosts;
  let (id, value) = match edit {
    ItemEdit::Add(value) => (None, value),
    ItemEdit::Remove {
      id,
      rules,
      version,
    } => {
      at_version(list, id, version, show)?;
      leave_rules(&mut setup.rules, id, ListKind::Hosts, &rules)?;
      list.retain(|item| item.id() != id);
      return Ok(id);
    }
    ItemEdit::Replace {
      id,
      value,
      version,
    } => {
      let old = at_version(list, id, version, show)?;
      (Some(id), keep_host_key(value, old.value())?)
    }
  };
  value.check().map_err(EditRefusal::Check)?;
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
  let (id, value) = match edit {
    ItemEdit::Add(value) => (None, value),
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
      at_version(&setup.rules, id, version, show)?;
      (Some(id), value)
    }
  };
  value.check().map_err(EditRefusal::Check)?;
  // This comes before the name, since a starter rule that is there already has the same name most of the time.
  value.check_starter(id, &setup.rules).map_err(EditRefusal::Check)?;
  let hosts = match value.hosts() {
    RuleHosts::Every => RuleHosts::Every,
    RuleHosts::Some(ids) => RuleHosts::Some(known(ids, &setup.hosts)?),
  };
  let destinations = known(value.destinations(), &setup.destinations)?;
  let value = Rule::new(value.name(), value.condition(), hosts, destinations, value.starter());
  put(&mut setup.rules, id, value)
}

fn is_same_address(new: Option<&Secret>, old: Option<&Secret>) -> bool {
  new.is_none() || new == old
}

/// Takes over the saved key of a TrueNAS host, which may only go where it went before.
fn keep_host_key(value: WatchedHost, old: &WatchedHost) -> Result<WatchedHost, EditRefusal> {
  let (
    HostSource::TrueNas {
      certificate,
      key: None,
      key_owner,
    },
    HostSource::TrueNas {
      certificate: old_certificate,
      key: Some(key),
      ..
    },
  ) = (value.source(), old.source())
  else {
    return Ok(value);
  };
  if value.address() != old.address() || certificate != old_certificate {
    return Err(EditRefusal::SecretAgain(Field::Key));
  }
  let source = HostSource::TrueNas {
    certificate: certificate.clone(),
    key: Some(key.clone()),
    key_owner: key_owner.clone(),
  };
  Ok(WatchedHost::new(value.name(), value.address(), source))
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

/// The items that a rule names, each once. All of them have to be there.
fn known<T: Named>(ids: &[ItemId], items: &[Item<T>]) -> Result<Vec<ItemId>, EditRefusal> {
  let mut known = Vec::new();
  for id in ids {
    if !items.iter().any(|item| item.id() == *id) {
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
  check_name(&value, id, list).map_err(EditRefusal::Check)?;
  if let Some(item) = id.and_then(|id| list.iter_mut().find(|item| item.id() == id)) {
    *item = item.changed(value);
    return Ok(item.id());
  }
  let id = new_id();
  list.push(Item::new(id, value));
  Ok(id)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod edit {
    use mako_model::{CheckError, Condition, Problem, Region, Starter};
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
        self.ok(Edit::Host(ItemEdit::Add(agent(name))))
      }

      fn add_rule(&mut self, name: &str, hosts: RuleHosts, destinations: Vec<ItemId>) -> ItemId {
        self.ok(Edit::Rule(ItemEdit::Add(rule(name, hosts, destinations))))
      }

      /// Makes a change that has to work.
      fn ok(&mut self, edit: Edit) -> ItemId {
        let edited = change(&self.0, edit).unwrap();
        self.0 = edited.setup;
        assert_eq!(self.0.check(), Ok(()));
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

    fn true_nas(address: &str, certificate: char, key: Option<&str>, owner: &str) -> WatchedHost {
      let source = HostSource::TrueNas {
        certificate: certificate.to_string().repeat(64),
        key: key.map(Secret::new),
        key_owner: owner.into(),
      };
      WatchedHost::new("nas", address, source)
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
    fn it_keeps_the_key_of_a_host_only_for_the_same_place() {
      let mut lab = Lab::default();
      let id = lab.ok(Edit::Host(ItemEdit::Add(true_nas("nas.lan", '0', Some("0000"), "sam"))));
      lab.ok(Edit::Host(replace(id, 1, true_nas("nas.lan", '0', None, "root"))));
      assert_eq!(*lab.0.hosts[0].value(), true_nas("nas.lan", '0', Some("0000"), "root"));
      for moved in [
        true_nas("other.lan", '0', None, "root"),
        true_nas("nas.lan", '1', None, "root"),
      ] {
        let refusal = lab.refused(Edit::Host(replace(id, 2, moved)));
        assert_eq!(refusal, EditRefusal::SecretAgain(Field::Key));
      }
      lab.ok(Edit::Host(replace(
        id,
        2,
        true_nas("other.lan", '1', Some("0001"), "root"),
      )));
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
      let id = lab.add_host("one");
      lab.ok(Edit::Host(replace(id, 1, agent("two"))));
      let now = lab.0.hosts[0].map(WatchedHost::shown);
      assert_eq!(now.version(), 2);
      let moved = EditRefusal::Moved(Some(ShownItem::Host(now)));
      assert_eq!(lab.refused(Edit::Host(replace(id, 1, agent("three")))), moved);
      assert_eq!(lab.refused(Edit::Host(remove(id, 1, &[]))), moved);
      lab.ok(Edit::Host(remove(id, 2, &[])));
      assert_eq!(
        lab.refused(Edit::Host(replace(id, 2, agent("three")))),
        EditRefusal::Moved(None)
      );
      assert_eq!(lab.refused(Edit::Host(remove(id, 2, &[]))), EditRefusal::Moved(None));
    }

    #[test]
    fn it_lets_two_change_different_items_in_any_order() {
      let mut lab = Lab::default();
      let (one, two) = (lab.add_host("one"), lab.add_host("two"));
      let edits = [
        Edit::Host(replace(one, 1, agent("uno"))),
        Edit::Host(replace(two, 1, agent("due"))),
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
        .hosts
        .iter()
        .map(|item| item.value().name().clone())
        .collect();
      assert_eq!(names, ["uno", "due"]);
    }

    #[test]
    fn it_names_the_field_that_is_wrong() {
      let mut lab = Lab::default();
      let id = lab.add_host("one");
      let missing = |field| check(field, Problem::Missing);
      assert_eq!(
        lab.refused(Edit::Host(ItemEdit::Add(agent("ONE")))),
        check(Field::Name, Problem::Taken)
      );
      assert_eq!(lab.refused(Edit::Host(ItemEdit::Add(agent(" ")))), missing(Field::Name));
      let keyless = true_nas("nas.lan", '0', None, "sam");
      assert_eq!(
        lab.refused(Edit::Host(ItemEdit::Add(keyless.clone()))),
        missing(Field::Key)
      );
      assert_eq!(lab.refused(Edit::Host(replace(id, 1, keyless))), missing(Field::Key));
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
      lab.ok(Edit::Host(remove(host, 1, &[id])));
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
      // Another Mako adds a rule with that host meanwhile.
      let second = lab.add_rule("second", RuleHosts::Some(vec![one, two]), vec![]);
      let now = vec![lab.0.rules[0].clone(), lab.0.rules[2].clone()];
      let before = lab.0.clone();
      assert_eq!(
        lab.refused(Edit::Host(remove(one, 1, &[first]))),
        EditRefusal::StillUsed(now)
      );
      assert_eq!(lab.0, before);
      lab.ok(Edit::Host(remove(one, 1, &[first, second])));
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
          (2, RuleHosts::Some(vec![]), 1),
          (1, RuleHosts::Every, 1),
          (2, RuleHosts::Some(vec![two]), 0),
        ]
      );
      lab.ok(Edit::Destination(remove(place, 1, &[first, every])));
      assert_eq!(
        state(&lab),
        [
          (3, RuleHosts::Some(vec![]), 0),
          (2, RuleHosts::Every, 0),
          (2, RuleHosts::Some(vec![two]), 0),
        ]
      );
      // The other Mako still has the rule from before.
      let late = Edit::Rule(replace(first, 1, rule("first", RuleHosts::Every, vec![])));
      assert!(matches!(lab.refused(late), EditRefusal::Moved(Some(_))));
    }
  }
}
