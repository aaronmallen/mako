//! Sends a message to a destination, each in its own form, and reads what the answer means.

mod webhook;

use mako_model::Service;

use crate::{
  call::{Answer, Call, Caller, Failure},
  message::{Message, Outcome, Scope, Verdict, Wait},
};

/// Sends a message once.
pub async fn send(caller: &Caller, service: &Service, message: &Message) -> Outcome {
  let Some(call) = call(service, message) else {
    // The setup was checked before, so its secrets are there.
    return failed(Failure::NoSuchAddress, Verdict::KeyRefused);
  };
  outcome(service, caller.send(call, &[]).await)
}

/// The request for a message, or nothing if the destination lacks its secret.
fn call(service: &Service, message: &Message) -> Option<Call> {
  match service {
    Service::Webhook {
      address,
      header,
    } => Some(webhook::call(address.as_ref()?, header.as_ref(), message)),
    _ => None,
  }
}

const fn failed(failure: Failure, verdict: Verdict) -> Outcome {
  Outcome {
    answer: Err(failure),
    verdict,
  }
}

fn outcome(service: &Service, answer: Result<Answer, Failure>) -> Outcome {
  let answer = match answer {
    Ok(answer) => answer,
    Err(failure) => return failed(failure, Verdict::TryLater(None)),
  };
  let verdict = match service {
    Service::Webhook {
      ..
    } => webhook::verdict(&answer),
    _ => Verdict::TryLater(None),
  };
  Outcome {
    answer: match verdict {
      Verdict::Arrived(_) => Ok(answer.status),
      _ => Err(Failure::Status(answer.status)),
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

  /// Sends a message to a server of the test in place of the real one, and gives the request and what came of it.
  pub(super) async fn exchange(service: &Service, message: &Message, reply: Reply) -> (Received, Outcome) {
    let site = Site::http();
    site.answer([reply]);
    let call = call(service, message).unwrap().to(&site);
    let outcome = outcome(service, Caller::new().send(call, &[]).await);
    (site.requests().remove(0), outcome)
  }

  /// A destination of the leak helper, which has a mark in each of its secrets.
  pub(super) fn marked(is_wanted: fn(&Service) -> bool) -> Service {
    let destinations = mako_stand_in::leaks::setup().destinations;
    let mut services = destinations.iter().map(|item| item.value().service());
    services.find(|service| is_wanted(service)).unwrap().clone()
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
      let outcome = send(&Caller::new(), &service, &Message::test(0)).await;
      assert_eq!(outcome, failed(Failure::NoAnswer, Verdict::TryLater(None)));
      assert!(outcome.may_have_arrived());
    }
  }
}
