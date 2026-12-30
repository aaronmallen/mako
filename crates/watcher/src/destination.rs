//! Sends a message to a destination, each in its own form, and reads what the answer means.

mod discord;
mod pager_duty;
mod sentry;
mod webhook;
mod words;

use mako_model::{CallFailure, Service};

use crate::{
  call::{Answer, Call, Caller},
  message::{Message, Outcome, Scope, Verdict, Wait},
};

/// Sends a message once. `now` is the time by the same clock as the one in the message.
pub async fn send(caller: &Caller, service: &Service, message: &Message, now: i64) -> Outcome {
  exchange(caller, service, call(service, message, now)).await
}

/// Ends what a test opened. Without it, the test stays open at a service where `test_stays_open`.
pub async fn send_test_end(caller: &Caller, service: &Service, test: &Message) -> Outcome {
  exchange(caller, service, end(service, test)).await
}

/// Whether a test opens something at this service that has to be closed again, with `send_test_end`.
pub const fn test_stays_open(service: &Service) -> bool {
  matches!(service, Service::PagerDuty { .. })
}

/// The request for a message, or nothing if the destination lacks its secret.
fn call(service: &Service, message: &Message, now: i64) -> Option<Call> {
  match service {
    Service::Discord {
      address,
    } => Some(discord::call(address.as_ref()?, message, now)),
    Service::PagerDuty {
      key,
      region,
    } => Some(pager_duty::call(key.as_ref()?, *region, message, now)),
    Service::Sentry {
      dsn,
    } => sentry::call(dsn.as_ref()?, message, now),
    Service::Webhook {
      address,
      header,
    } => Some(webhook::call(address.as_ref()?, header.as_ref(), message)),
  }
}

/// The request that closes a test, where one is needed.
fn end(service: &Service, test: &Message) -> Option<Call> {
  match service {
    Service::PagerDuty {
      key,
      region,
    } => Some(pager_duty::end(key.as_ref()?, *region, test)),
    _ => None,
  }
}

async fn exchange(caller: &Caller, service: &Service, call: Option<Call>) -> Outcome {
  let headers = [&discord::HEADERS[..], &sentry::HEADERS].concat();
  match call {
    Some(call) => outcome(service, caller.send(call, &headers).await),
    // The setup was checked before, so its secrets are there.
    None => failed(CallFailure::NoSuchAddress, Verdict::KeyRefused),
  }
}

const fn failed(failure: CallFailure, verdict: Verdict) -> Outcome {
  Outcome {
    answer: Err(failure),
    verdict,
  }
}

fn outcome(service: &Service, answer: Result<Answer, CallFailure>) -> Outcome {
  let answer = match answer {
    Ok(answer) => answer,
    Err(failure) => return failed(failure, Verdict::TryLater(None)),
  };
  let verdict = match service {
    Service::Discord {
      address: Some(address),
    } if discord::lacks_thread(address, &answer) => return failed(CallFailure::NoThread, Verdict::KeyRefused),
    Service::Discord {
      ..
    } => discord::verdict(&answer),
    Service::PagerDuty {
      ..
    } => pager_duty::verdict(&answer),
    Service::Sentry {
      ..
    } => sentry::verdict(&answer),
    Service::Webhook {
      ..
    } => webhook::verdict(&answer),
  };
  Outcome {
    answer: match verdict {
      Verdict::Arrived(_) => Ok(answer.status),
      _ => Err(CallFailure::Status(answer.status)),
    },
    verdict,
  }
}

/// A wait that holds for this one destination.
fn wait(time: Option<std::time::Duration>) -> Option<Wait> {
  time.map(|time| Wait {
    scope: Scope::Destination,
    time,
  })
}

#[cfg(test)]
mod tests {
  use mako_stand_in::{Received, Reply, Site};

  use super::*;

  /// When the messages of the tests go out: at once.
  pub(super) const NOW: i64 = 9000;

  /// A destination of the leak helper, which has a mark in each of its secrets.
  pub(super) fn marked(is_wanted: fn(&Service) -> bool) -> Service {
    let destinations = mako_stand_in::leaks::setup().destinations;
    let mut services = destinations.iter().map(|item| item.value().service());
    services.find(|service| is_wanted(service)).unwrap().clone()
  }

  /// The same for the end of a test.
  pub(super) async fn try_end(service: &Service, test: &Message, reply: Reply) -> (Received, Outcome) {
    try_call(service, end(service, test), reply).await
  }

  /// Sends a message to a server of the test in place of the real one, and gives the request and what came of it.
  pub(super) async fn try_message(service: &Service, message: &Message, reply: Reply) -> (Received, Outcome) {
    try_call(service, call(service, message, NOW), reply).await
  }

  async fn try_call(service: &Service, call: Option<Call>, reply: Reply) -> (Received, Outcome) {
    let site = Site::http();
    site.answer([reply]);
    let outcome = exchange(&Caller::new(), service, Some(call.unwrap().to(&site))).await;
    (site.requests().remove(0), outcome)
  }

  mod send {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_tries_later_without_an_answer() {
      let site = Site::http();
      site.answer([Reply::Hangup]);
      let service = Service::Webhook {
        address: Some(mako_model::Secret::new(site.url())),
        header: None,
      };
      let outcome = send(&Caller::new(), &service, &Message::test(0), NOW).await;
      assert_eq!(outcome, failed(CallFailure::NoAnswer, Verdict::TryLater(None)));
      assert!(outcome.may_have_arrived());
    }
  }
}
