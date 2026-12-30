//! Makes a key for Mako, over a connection that a person signed in to.

use std::fmt;

use getset::{CopyGetters, Getters};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::sign_in::Session;

/// The longest name that TrueNAS takes, in characters.
const LONGEST_NAME: usize = 200;
/// How many keys may have the same name but for a number.
const MOST_NAMES: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
  /// TrueNAS saves a key before its last step, so an error or a lost answer can leave one there.
  #[error("Mako cannot tell whether TrueNAS made a key. Look for one called \"{name}\" at {address} and delete it.")]
  MayRemain { address: String, name: String },
  #[error("TrueNAS already has {MOST_NAMES} keys called \"{0}\". Delete those that no Mako uses, then sign in again.")]
  NamesTaken(String),
  #[error("This account may not make API keys. Sign in with one that can, or paste a key you made yourself.")]
  NotAllowed,
  #[error("TrueNAS made no key: {0}")]
  Refused(String),
}

/// A key that Mako made. The part that is secret shows up in no `Debug` output.
#[derive(Clone, CopyGetters, Getters)]
pub struct NewKey {
  #[getset(get = "pub")]
  address: String,
  /// The certificate that TrueNAS showed while Mako was signed in.
  #[getset(get = "pub")]
  certificate: String,
  id: u64,
  #[getset(get = "pub")]
  key: Zeroizing<String>,
  #[getset(get = "pub")]
  name: String,
  #[getset(get = "pub")]
  owner: String,
}

impl fmt::Debug for NewKey {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("NewKey")
      .field("id", &self.id)
      .field("name", &self.name)
      .finish_non_exhaustive()
  }
}

enum Refusal {
  NameTaken,
  NotAllowed,
  Other(String),
  /// TrueNAS may have made the key before this went wrong.
  Unclear,
}

impl Session {
  /// Deletes a key that this Mako just made.
  pub async fn delete_key(&mut self, key: &NewKey) -> Result<(), KeyError> {
    match self.client.call("api_key.delete", json!([key.id])).await {
      Ok(Value::Bool(true)) => Ok(()),
      _ => Err(KeyError::MayRemain {
        address: key.address.clone(),
        name: key.name.clone(),
      }),
    }
  }

  /// Makes a key that belongs to the account that signed in and never ends. Another key that has the name already stays
  /// as it is, and this one gets a number.
  pub async fn make_key(&mut self, computer: &str) -> Result<NewKey, KeyError> {
    for number in 1..=MOST_NAMES {
      let name = key_name(computer, number);
      let may_remain = KeyError::MayRemain {
        address: self.address.clone(),
        name: name.clone(),
      };
      let params = json!([{"name":name,"username":self.owner}]);
      let Ok(mut answer) = self.client.exchange("api_key.create", params).await else {
        return Err(may_remain);
      };
      if let Some(error) = answer.get("error") {
        match refusal(error) {
          Refusal::NameTaken => continue,
          Refusal::NotAllowed => return Err(KeyError::NotAllowed),
          Refusal::Other(reason) => return Err(KeyError::Refused(reason)),
          Refusal::Unclear => return Err(may_remain),
        }
      }
      let Some((id, key)) = made(&mut answer["result"]) else {
        return Err(may_remain);
      };
      return Ok(NewKey {
        address: self.address.clone(),
        certificate: self.certificate.clone(),
        id,
        key,
        name,
        owner: self.owner.clone(),
      });
    }
    Err(KeyError::NamesTaken(key_name(computer, 1)))
  }
}

pub fn key_name(computer: &str, number: usize) -> String {
  let computer = one_line(computer);
  let computer = if computer.is_empty() {
    "an unnamed computer"
  } else {
    &computer
  };
  let suffix = if number == 1 {
    String::new()
  } else {
    format!(" {number}")
  };
  let name: String = format!("Mako on {computer}")
    .chars()
    .take(LONGEST_NAME - suffix.len())
    .collect();
  format!("{}{suffix}", name.trim_end())
}

/// Takes the key out of a good answer. Its number stands in front, and must be the one that TrueNAS names.
fn made(result: &mut Value) -> Option<(u64, Zeroizing<String>)> {
  let id = result["id"].as_u64()?;
  let Value::String(key) = result.get_mut("key")?.take() else {
    return None;
  };
  let key = Zeroizing::new(key);
  let (number, secret) = key.split_once('-')?;
  (number == id.to_string() && !secret.is_empty()).then_some(())?;
  Some((id, key))
}

fn one_line(text: &str) -> String {
  let text = text.replace(char::is_control, " ");
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn refusal(error: &Value) -> Refusal {
  const EACCES: i64 = 13;
  const INVALID_PARAMS: i64 = -32602;
  if error["data"]["error"] == EACCES {
    return Refusal::NotAllowed;
  }
  if error["code"] != INVALID_PARAMS {
    return Refusal::Unclear;
  }
  // Each entry holds a field, a message and an error number.
  let details = error["data"]["extra"].as_array().map(Vec::as_slice).unwrap_or_default();
  let reasons: Vec<&str> = details.iter().filter_map(|detail| detail[1].as_str()).collect();
  if !reasons.is_empty() && reasons.iter().all(|reason| reason.contains("must be unique")) {
    return Refusal::NameTaken;
  }
  let reason = if reasons.is_empty() {
    error["data"]["reason"]
      .as_str()
      .unwrap_or("it gave no reason")
      .to_owned()
  } else {
    reasons.join(" ")
  };
  Refusal::Other(one_line(&reason).chars().take(LONGEST_NAME).collect())
}

#[cfg(test)]
mod tests {
  use mako_model::{SourceType, Target};

  use super::{
    super::{
      client::NEWEST,
      sign_in::{SignIn, Step},
      stand_in::{Answer, Certificate, OLDER, OWNER, PASSWORD, StandIn},
    },
    *,
  };

  const SECRET: &str = "MarkedNewSecret";

  fn invalid(reasons: &[&str]) -> Answer {
    let extra: Vec<Value> = reasons
      .iter()
      .map(|reason| json!(["api_key_create", reason, 22]))
      .collect();
    Answer::Error(json!({
      "code":-32602,"message":"Invalid params",
      "data":{"error":22,"errname":"EINVAL","reason":"[EINVAL] api_key_create:\n  not  good","extra":extra}
    }))
  }

  async fn session(nas: &StandIn) -> Session {
    let host = Target::new("nas", &nas.address, SourceType::TrueNas);
    let password = Zeroizing::new(PASSWORD.into());
    let Step::Done(session) = SignIn::start(&host, OWNER, password, None).await.unwrap() else {
      panic!("TrueNAS asked for a code");
    };
    session
  }

  mod key_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_every_computer_a_name_that_truenas_takes() {
      assert_eq!(key_name(" work\tstation\n", 1), "Mako on work station");
      assert_eq!(key_name("\0", 2), "Mako on an unnamed computer 2");
      for computer in ["x".repeat(500), "é ".repeat(300)] {
        for number in [1, 9, 20] {
          let name = key_name(&computer, number);
          assert!((190..=200).contains(&name.chars().count()), "{name}");
          assert!(!name.contains("  "));
          assert_eq!(name.ends_with(&format!(" {number}")), number > 1);
        }
      }
    }
  }

  mod session {
    use super::*;

    mod delete_key {
      use super::*;

      #[tokio::test]
      async fn it_names_a_key_that_it_could_not_delete() {
        let nas = StandIn::start(NEWEST).await;
        nas.on("api_key.delete", |_| Answer::HangUp);
        let mut session = session(&nas).await;
        let key = session.make_key("workstation").await.unwrap();
        let error = session.delete_key(&key).await.unwrap_err();
        assert!(error.to_string().contains("\"Mako on workstation\""), "{error}");
      }
    }

    mod make_key {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_adds_a_number_to_a_name_that_is_taken() {
        let nas = StandIn::start(NEWEST).await;
        let mut left = 2;
        nas.on("api_key.create", move |_| {
          if left == 0 {
            return Answer::Usual;
          }
          left -= 1;
          invalid(&["name must be unique"])
        });
        let mut session = session(&nas).await;
        let key = session.make_key("workstation").await.unwrap();
        assert_eq!(key.name(), "Mako on workstation 3");

        nas.script().received.clear();
        nas.on("api_key.create", |_| invalid(&["name must be unique"]));
        let error = session.make_key("workstation").await.unwrap_err();
        assert!(matches!(&error, KeyError::NamesTaken(name) if name == "Mako on workstation"));
        let script = nas.script();
        assert_eq!(script.received.len(), 20);
        assert_eq!(script.received[19].1[0]["name"], "Mako on workstation 20");
        assert!(script.received.iter().all(|(method, _)| method == "api_key.create"));
      }

      #[tokio::test]
      async fn it_makes_a_key_for_the_account_that_signed_in() {
        for version in [OLDER, NEWEST] {
          let nas = StandIn::start(version).await;
          let mut session = session(&nas).await;
          let key = session.make_key("workstation").await.unwrap();
          assert_eq!(key.name(), "Mako on workstation");
          assert_eq!(key.owner(), OWNER);
          assert_eq!(key.address(), &nas.address);
          let shown = nas.script().certificate.as_ref().map(Certificate::fingerprint);
          assert_eq!(Some(key.certificate()), shown.as_ref());
          assert!(key.key().starts_with("8-"));
          assert!(!format!("{key:?} {session:?}").contains(key.key().split_once('-').unwrap().1));
          let sent = nas.script().received.last().cloned().unwrap();
          assert_eq!(
            sent,
            (
              "api_key.create".into(),
              json!([{"name":"Mako on workstation","username":OWNER}])
            )
          );
          assert_eq!(nas.calls("privilege.become_readonly"), 0);
          session.delete_key(&key).await.unwrap();
          assert_eq!(
            nas.script().received.last().unwrap(),
            &("api_key.delete".into(), json!([8]))
          );
        }
      }

      #[tokio::test]
      async fn it_tells_a_clear_no_from_a_key_that_may_remain() {
        type Handler = fn(&Value) -> Answer;
        let cases: [(Handler, &str); 9] = [
          (
            |_| Answer::Error(json!({"code":-32001,"data":{"error":13,"reason":"[EACCES] no"}})),
            "This account may not make API keys",
          ),
          (
            |_| invalid(&["User lacks privilege\nrole membership."]),
            "TrueNAS made no key: User lacks privilege role membership.",
          ),
          (
            |_| invalid(&[]),
            "TrueNAS made no key: [EINVAL] api_key_create: not good",
          ),
          (
            |_| invalid(&["name must be unique", "User does not exist."]),
            "TrueNAS made no key: name must be unique User does not exist.",
          ),
          (
            |_| Answer::Error(json!({"code":-32001,"data":{"error":14,"reason":SECRET}})),
            "may",
          ),
          (|_| Answer::HangUp, "may"),
          (|_| Answer::Result(json!({"key":format!("9-{SECRET}")})), "may"),
          (|_| Answer::Result(json!({"id":8,"key":format!("9-{SECRET}")})), "may"),
          (|_| Answer::Result(json!(format!("9-{SECRET}"))), "may"),
        ];
        for (handler, message) in cases {
          let nas = StandIn::start(NEWEST).await;
          nas.on("api_key.create", handler);
          let error = session(&nas).await.make_key("workstation").await.unwrap_err();
          assert!(!format!("{error:?} {error}").contains(SECRET), "{error:?}");
          if message == "may" {
            assert!(
              matches!(&error, KeyError::MayRemain { address, name }
                if *address == nas.address && name == "Mako on workstation"),
              "{error}"
            );
          } else {
            assert!(error.to_string().starts_with(message), "{error}");
          }
          assert_eq!(nas.calls("api_key.create"), 1);
          assert_eq!(nas.calls("api_key.delete"), 0);
        }
      }
    }
  }
}
