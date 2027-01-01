use mako_model::{Latency, Reported, Reports, Snapshot, Tasks, UpdateOrders};

use super::sight::Agent;

/// How many readings have to lack a value before the host counts as one that does not report it.
const ENOUGH: u8 = 10;

#[derive(Clone, Copy, Debug, Default)]
struct Count {
  is_there: bool,
  missing: u8,
}

impl Count {
  const fn add(&mut self, is_there: bool) {
    self.is_there |= is_there;
    self.missing = self.missing.saturating_add(!is_there as u8);
  }

  const fn reported(self) -> Reported {
    if self.is_there {
      Reported::Yes
    } else if self.missing >= ENOUGH {
      Reported::No
    } else {
      Reported::Unknown
    }
  }
}

/// Counts what the readings of one host hold.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Counts {
  cpu_temperature: Count,
  gpu: Count,
  gpu_temperature: Count,
  latency: Reported,
  load: Count,
  /// What the last reading said for sure: about apps, and about their need for action.
  tasks: Option<(Reported, Reported)>,
}

impl Counts {
  pub(super) fn reports(&self, agent: Option<&Agent>) -> Reports {
    let (apps, needs_action) = self.tasks.unwrap_or_default();
    Reports {
      agent_update: match agent {
        Some(agent) => sure(agent.orders != Some(UpdateOrders::Off)),
        // An agent says who it is before its first reading.
        None if self.tasks.is_some() => Reported::No,
        None => Reported::Unknown,
      },
      apps,
      cpu_temperature: self.cpu_temperature.reported(),
      gpu: self.gpu.reported(),
      gpu_temperature: self.gpu_temperature.reported(),
      latency: self.latency,
      load: self.load.reported(),
      needs_action,
    }
  }

  pub(super) fn take(&mut self, snapshot: &Snapshot, agent: Option<&Agent>) {
    let gpus = snapshot.gpus();
    self.cpu_temperature.add(snapshot.cpu_temperature().is_some());
    self.gpu.add(!gpus.is_empty());
    self
      .gpu_temperature
      .add(gpus.iter().any(|gpu| gpu.temperature().is_some()));
    // Even a long run of missed replies says nothing about whether the host can answer.
    match snapshot.latency() {
      Latency::Local => self.latency = Reported::No,
      Latency::Milliseconds(_) => self.latency = Reported::Yes,
      Latency::Busy | Latency::NoAnswer | Latency::Pending => {}
    }
    self.load.add(snapshot.load().is_some());
    if agent.is_some() && snapshot.load().is_none() {
      // An agent on Windows, which has no such thing. The other agents send it with every reading.
      self.load.missing = ENOUGH;
    }
    self.tasks = Some(match snapshot.tasks() {
      Tasks::Apps(_) => {
        let apps = if snapshot.apps().is_some() || self.has_apps() {
          Reported::Yes
        } else {
          Reported::Unknown
        };
        (apps, sure(snapshot.can_need_action()))
      }
      Tasks::Processes(_) => (Reported::No, Reported::No),
    });
  }

  fn has_apps(&self) -> bool {
    self.tasks.is_some_and(|(apps, _)| apps == Reported::Yes)
  }
}

const fn sure(is_there: bool) -> Reported {
  if is_there { Reported::Yes } else { Reported::No }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod counts {
    use super::*;

    mod reports {
      use mako_model::{App, Gpu};
      use pretty_assertions::assert_eq;

      use super::*;

      fn agent(orders: UpdateOrders) -> Agent {
        Agent {
          orders: Some(orders),
          version: "26.12.2".into(),
        }
      }

      #[test]
      fn it_keeps_latency_unknown_until_a_reply_and_remembers_it_after_gaps() {
        let mut counts = Counts::default();
        let mut local = counts;
        local.take(&Snapshot::default().with_latency(Latency::Local), None);
        assert_eq!(local.reports(None).latency, Reported::No);
        for expected in [Reported::Unknown, Reported::Yes] {
          if expected == Reported::Yes {
            counts.take(&Snapshot::default().with_latency(Latency::Milliseconds(0.4)), None);
          }
          for _ in 0..20 {
            counts.take(&Snapshot::default().with_latency(Latency::NoAnswer), None);
          }
          assert_eq!(counts.reports(None).latency, expected);
        }
      }

      #[test]
      fn it_knows_what_an_agent_reports() {
        let agent = agent(UpdateOrders::Accepted);
        let mut counts = Counts::default();
        assert_eq!(counts.reports(None), Reports::default());
        let plain = Snapshot::default().with_load(Some([1.0, 1.0, 1.0]));
        let expected = Reports {
          agent_update: Reported::Yes,
          apps: Reported::No,
          load: Reported::Yes,
          needs_action: Reported::No,
          ..Reports::default()
        };
        for _ in 0..9 {
          counts.take(&plain, Some(&agent));
          assert_eq!(counts.reports(Some(&agent)), expected);
        }
        let mut without = counts;
        without.take(&plain, Some(&agent));
        let nothing = Reports {
          cpu_temperature: Reported::No,
          gpu: Reported::No,
          gpu_temperature: Reported::No,
          ..expected
        };
        assert_eq!(without.reports(Some(&agent)), nothing);
        // One reading with a value is enough, and it stays known.
        let gpu = Gpu::new("gpu", 5.0).with_temperature(Some(40.0));
        counts.take(&plain.clone().with_gpus(vec![gpu]), Some(&agent));
        counts.take(&plain, Some(&agent));
        assert_eq!(
          counts.reports(Some(&agent)),
          Reports {
            cpu_temperature: Reported::No,
            gpu: Reported::Yes,
            gpu_temperature: Reported::Yes,
            ..expected
          }
        );
      }

      #[test]
      fn it_knows_windows_and_an_agent_without_updates_from_the_first_reading() {
        let agent = agent(UpdateOrders::Off);
        let mut counts = Counts::default();
        counts.take(&Snapshot::default(), Some(&agent));
        let reports = counts.reports(Some(&agent));
        assert_eq!((reports.agent_update, reports.load), (Reported::No, Reported::No));
      }

      #[test]
      fn it_says_the_same_of_an_agent_that_sends_only_the_basics() {
        let agent = agent(UpdateOrders::Accepted);
        let process = mako_model::Process::new(7, "sshd", "sam", 1.0, 2);
        let whole = Snapshot::default()
          .with_can_need_action(true)
          .with_containers(Some(Vec::new()))
          .with_load(Some([1.0, 1.0, 1.0]))
          .with_tasks(Tasks::Processes(vec![process]));
        let reports = [whole.basics(), whole].map(|snapshot| {
          let mut counts = Counts::default();
          counts.take(&snapshot, Some(&agent));
          counts.reports(Some(&agent))
        });
        assert_eq!(reports[0], reports[1]);
      }

      #[test]
      fn it_waits_for_the_app_list_of_truenas() {
        for (can_need_action, needs_action) in [(false, Reported::No), (true, Reported::Yes)] {
          let mut counts = Counts::default();
          let early = Snapshot::default()
            .with_can_need_action(can_need_action)
            .with_tasks(Tasks::Apps(Vec::<App>::new()));
          let told = |counts: &Counts| {
            let reports = counts.reports(None);
            (reports.agent_update, reports.apps, reports.needs_action, reports.load)
          };
          counts.take(&early, None);
          assert_eq!(
            told(&counts),
            (Reported::No, Reported::Unknown, needs_action, Reported::Unknown)
          );
          counts.take(&early.clone().with_apps_known(true), None);
          // It connects again, and the list is late.
          counts.take(&early, None);
          assert_eq!(
            told(&counts),
            (Reported::No, Reported::Yes, needs_action, Reported::Unknown)
          );
        }
      }
    }
  }
}
