//! Signs in to TrueNAS as a person does, with a password and a code. Mako does this once, to make a key of its own.
//!
//! The password, the code and the messages that hold them are cleared as soon as Mako is done with them. The buffers
//! inside the WebSocket and TLS libraries are out of reach.

use std::fmt;

use mako_model::Target;
use serde::Serialize;
use serde_json::{Value, json};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use super::{
  client::{Client, NEWEST},
  new_key::{self, KeyError, NewKey},
};
use crate::{Error, tls::Trust};

/// How many codes a person can try before the password is asked for again. TrueNAS 25.10 allows one more.
const CODE_TRIES: u8 = 3;
const OPTIONS: Options = Options {
  user_info: false,
};

enum Answer {
  CodeRequired,
  Refused,
  Success,
}

#[derive(Serialize)]
#[serde(tag = "mechanism")]
enum Login<'a> {
  #[serde(rename = "OTP_TOKEN")]
  Code { login_options: Options, otp_token: &'a str },
  #[serde(rename = "PASSWORD_PLAIN")]
  Password {
    login_options: Options,
    password: &'a str,
    username: &'a str,
  },
}

#[derive(Serialize)]
struct Options {
  user_info: bool,
}

/// A connection that is signed in as a person.
pub struct Session {
  pub(super) address: String,
  pub(super) certificate: String,
  pub(super) client: Client,
  pub(super) owner: String,
}

impl Session {
  /// The certificate that TrueNAS showed during the whole sign-in.
  pub fn certificate(&self) -> &str {
    &self.certificate
  }

  /// Deletes a key that this Mako just made.
  pub async fn delete_key(&mut self, key: &NewKey) -> Result<(), KeyError> {
    new_key::delete(&mut self.client, key).await
  }

  /// Makes a key that belongs to the account that signed in. When another key has its name, this one gets a number.
  pub async fn make_key(&mut self, computer: &str) -> Result<NewKey, KeyError> {
    new_key::make(self, computer).await
  }

  /// The name of the account, as TrueNAS writes it.
  pub fn owner(&self) -> &str {
    &self.owner
  }
}

impl fmt::Debug for Session {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("Session")
      .field("owner", &self.owner)
      .finish_non_exhaustive()
  }
}

/// A sign-in that waits for a code. Dropping it ends the sign-in.
pub struct SignIn {
  address: String,
  certificate: Option<String>,
  /// The connection on which TrueNAS waits for a code, if there is one.
  client: Option<Client>,
  password: Zeroizing<String>,
  tries_left: u8,
  url: Url,
  username: String,
}

impl SignIn {
  /// Signs in to the address of a host. With the certificate that Mako saved for it, no other one gets the password.
  pub async fn start(
    host: &Target,
    username: &str,
    password: Zeroizing<String>,
    certificate: Option<String>,
  ) -> Result<Step, SignInError> {
    let url = host.url().map_err(Error::from)?;
    if url.scheme() == "http" {
      return Err(SignInError::PlainHttp);
    }
    let mut sign_in = Self {
      address: host.address().clone(),
      certificate,
      client: None,
      password,
      tries_left: CODE_TRIES,
      url,
      username: username.trim().to_owned(),
    };
    match sign_in.send_password().await? {
      (client, true) => {
        sign_in.client = Some(client);
        Ok(Step::Code(sign_in))
      }
      (client, false) => Ok(Step::Done(sign_in.finish(client).await?)),
    }
  }

  /// Sends a code. After `WrongCode`, and after a lost connection, the next one can follow.
  pub async fn send_code(&mut self, code: Zeroizing<String>) -> Result<Session, SignInError> {
    if self.tries_left == 0 {
      return Err(SignInError::NoCodeTriesLeft);
    }
    loop {
      let waiting = self.client.take();
      let is_old = waiting.is_some();
      let mut client = match waiting {
        Some(client) => client,
        // TrueNAS took this password before, so sending it again is no guess.
        None => match self.send_password().await? {
          (client, true) => client,
          (client, false) => return self.finish(client).await,
        },
      };
      let login = Login::Code {
        login_options: OPTIONS,
        otp_token: code.trim(),
      };
      let answer = match client.call("auth.login_ex", [login]).await {
        // TrueNAS may have closed the connection while the person looked for the code.
        Err(Error::Closed | Error::Io(_) | Error::WebSocket(_)) if is_old => continue,
        answer => answer?,
      };
      return match read(&answer)? {
        Answer::Success => self.finish(client).await,
        Answer::CodeRequired => {
          self.client = Some(client);
          Err(self.count_wrong_code())
        }
        // TrueNAS 27 forgets the sign-in after each wrong code. 25.10 does so only when it takes no more of them.
        Answer::Refused if client.version() == NEWEST => Err(self.count_wrong_code()),
        Answer::Refused => {
          self.tries_left = 0;
          Err(self.count_wrong_code())
        }
      };
    }
  }

  pub const fn tries_left(&self) -> u8 {
    self.tries_left
  }

  fn count_wrong_code(&mut self) -> SignInError {
    self.tries_left = self.tries_left.saturating_sub(1);
    if self.tries_left > 0 {
      return SignInError::WrongCode {
        left: self.tries_left,
      };
    }
    self.client = None;
    self.password.zeroize();
    SignInError::NoCodeTriesLeft
  }

  async fn finish(&mut self, mut client: Client) -> Result<Session, SignInError> {
    self.password.zeroize();
    let me = client.call("auth.me", json!([])).await?;
    let owner = super::owner_name(&me).ok_or_else(|| Error::Protocol("TrueNAS did not name this account".into()))?;
    let certificate = client
      .certificate()
      .ok_or_else(|| Error::Protocol("TrueNAS showed no certificate".into()))?;
    Ok(Session {
      address: self.address.clone(),
      certificate,
      client,
      owner,
    })
  }

  /// Connects and sends the password, and says whether TrueNAS wants a code as well.
  async fn send_password(&mut self) -> Result<(Client, bool), SignInError> {
    let mut client = Client::connect(&self.url, Trust::Pinned(self.certificate.clone())).await?;
    self.certificate = client.certificate();
    let login = Login::Password {
      login_options: OPTIONS,
      password: &self.password,
      username: &self.username,
    };
    let answer = client.call("auth.login_ex", [login]).await?;
    match read(&answer)? {
      Answer::CodeRequired => Ok((client, true)),
      Answer::Refused => Err(SignInError::WrongPassword),
      Answer::Success => Ok((client, false)),
    }
  }
}

impl fmt::Debug for SignIn {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("SignIn")
      .field("tries_left", &self.tries_left)
      .finish_non_exhaustive()
  }
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
  #[error("{}", another_address(.0))]
  AnotherAddress(Vec<String>),
  #[error(transparent)]
  Connection(#[from] Error),
  #[error("This account may not use the TrueNAS API. Sign in with another account, or give this one API access.")]
  NoAccess,
  #[error("No more code tries for this sign-in. Start again with your username and password.")]
  NoCodeTriesLeft,
  #[error("This account's password has expired. Change it in TrueNAS, then sign in again.")]
  PasswordExpired,
  #[error("Mako sends no password or key to an http:// address. Change the address to https://.")]
  PlainHttp,
  #[error("That code was wrong. Enter a new one. Tries left: {left}.")]
  WrongCode { left: u8 },
  #[error("TrueNAS did not accept that username or password.")]
  WrongPassword,
}

/// Where a sign-in stands after TrueNAS answered.
#[derive(Debug)]
pub enum Step {
  /// The account has two-factor login, so TrueNAS wants a code.
  Code(SignIn),
  Done(Session),
}

fn another_address(urls: &[String]) -> String {
  if urls.is_empty() {
    "TrueNAS wants the sign-in on another address.".into()
  } else {
    format!("TrueNAS wants the sign-in on {}.", urls.join(" or "))
  }
}

fn read(answer: &Value) -> Result<Answer, SignInError> {
  match answer["response_type"].as_str() {
    Some("AUTH_ERR") => Ok(Answer::Refused),
    Some("DENIED") => Err(SignInError::NoAccess),
    Some("EXPIRED") => Err(SignInError::PasswordExpired),
    Some("OTP_REQUIRED") => Ok(Answer::CodeRequired),
    Some("REDIRECT") => {
      let urls = answer["urls"].as_array().map(Vec::as_slice).unwrap_or_default();
      let urls = urls.iter().filter_map(Value::as_str);
      let urls = urls.filter(|url| url.len() <= 200 && !url.chars().any(char::is_control));
      Err(SignInError::AnotherAddress(
        urls.take(4).map(ToOwned::to_owned).collect(),
      ))
    }
    Some("SUCCESS") => Ok(Answer::Success),
    _ => Err(Error::Protocol("TrueNAS answered the sign-in in a way that Mako cannot read".into()).into()),
  }
}

#[cfg(test)]
mod tests {
  use mako_model::SourceType;
  use tokio_tungstenite::tungstenite::http::StatusCode;

  use super::{
    super::stand_in::{self, Certificate, OLDER, OWNER, PASSWORD, StandIn},
    *,
  };
  use crate::recorder;

  mod sign_in {
    use pretty_assertions::assert_eq;

    use super::*;

    const WRONG: &str = "marked-000000";

    fn assert_changed(error: &SignInError, first: &str, second: &Certificate) {
      let SignInError::Connection(Error::CertificateChanged {
        known,
        presented,
      }) = error
      else {
        panic!("{error}");
      };
      assert_eq!((known.as_str(), presented), (first, &second.fingerprint()));
    }

    fn assert_secret(shown: &impl fmt::Debug) {
      let all = format!("{shown:?} {}", recorder::text());
      for secret in [PASSWORD, stand_in::CODE, WRONG] {
        assert!(!all.contains(secret), "{all}");
      }
    }

    fn code(code: &str) -> Zeroizing<String> {
      Zeroizing::new(code.into())
    }

    async fn server(version: &'static str, asks_for_code: bool) -> StandIn {
      recorder::start();
      let nas = StandIn::start(version).await;
      nas.script().asks_for_code = asks_for_code;
      nas
    }

    async fn start(nas: &StandIn, password: &str, certificate: Option<String>) -> Result<Step, SignInError> {
      let host = Target::new("nas", &nas.address, SourceType::TrueNas);
      SignIn::start(&host, OWNER, Zeroizing::new(password.into()), certificate).await
    }

    async fn start_with_code(nas: &StandIn) -> SignIn {
      let Step::Code(sign_in) = start(nas, PASSWORD, None).await.unwrap() else {
        panic!("TrueNAS asks for a code");
      };
      sign_in
    }

    mod send_code {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_goes_on_after_the_connection_closed() {
        for version in [OLDER, NEWEST] {
          let nas = server(version, true).await;
          let mut sign_in = start_with_code(&nas).await;
          nas.hang_up().await;
          let session = sign_in.send_code(code(stand_in::CODE)).await.unwrap();
          assert_eq!(session.owner(), OWNER);
          assert_eq!(nas.calls_with("PASSWORD_PLAIN"), 2);
        }
      }

      #[tokio::test]
      async fn it_holds_the_first_certificate_for_the_whole_sign_in() {
        let nas = server(OLDER, false).await;
        let first = nas.script().certificate.as_ref().unwrap().fingerprint();
        let second = Certificate::self_signed();
        nas.script().next_certificate = Some(second.clone());
        let error = start(&nas, PASSWORD, None).await.unwrap_err();
        assert_changed(&error, &first, &second);
        assert!(nas.script().received.is_empty());

        let nas = server(NEWEST, true).await;
        let first = nas.script().certificate.as_ref().unwrap().fingerprint();
        let mut sign_in = start_with_code(&nas).await;
        sign_in.send_code(code(WRONG)).await.unwrap_err();
        nas.script().certificate = Some(second.clone());
        let error = sign_in.send_code(code(stand_in::CODE)).await.unwrap_err();
        assert_changed(&error, &first, &second);
        assert_eq!(nas.script().received.len(), 2);
      }

      #[tokio::test]
      async fn it_stops_after_three_wrong_codes() {
        for version in [OLDER, NEWEST] {
          let nas = server(version, true).await;
          let mut sign_in = start_with_code(&nas).await;
          for _ in 0..2 {
            sign_in.send_code(code(WRONG)).await.unwrap_err();
          }
          for _ in 0..2 {
            let error = sign_in.send_code(code(WRONG)).await.unwrap_err();
            assert!(matches!(error, SignInError::NoCodeTriesLeft), "{error}");
          }
          assert_eq!(nas.calls_with("OTP_TOKEN"), 3);
          assert!(sign_in.password.is_empty());
        }
      }

      #[tokio::test]
      async fn it_takes_another_code_after_a_wrong_one() {
        for (version, passwords) in [(OLDER, 1), (NEWEST, 2)] {
          let nas = server(version, true).await;
          let mut sign_in = start_with_code(&nas).await;
          assert_secret(&sign_in);
          let error = sign_in.send_code(code(WRONG)).await.unwrap_err();
          assert!(
            matches!(
              error,
              SignInError::WrongCode {
                left: 2
              }
            ),
            "{error}"
          );
          assert_secret(&error);
          let session = sign_in.send_code(code(&format!(" {} ", stand_in::CODE))).await.unwrap();
          assert_eq!(session.owner(), OWNER);
          assert_eq!(nas.calls_with("PASSWORD_PLAIN"), passwords);
        }
      }
    }

    mod start {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_names_each_refusal() {
        type Check = fn(&SignInError) -> bool;
        let cases: [(Value, Check); 7] = [
          (json!({"response_type":"AUTH_ERR"}), |error| {
            matches!(error, SignInError::WrongPassword)
          }),
          (json!({"response_type":"EXPIRED"}), |error| {
            matches!(error, SignInError::PasswordExpired)
          }),
          (json!({"response_type":"DENIED"}), |error| {
            matches!(error, SignInError::NoAccess)
          }),
          (
            json!({"response_type":"REDIRECT","urls":["https://192.0.2.7", "bad\nline", 5]}),
            |error| error.to_string() == "TrueNAS wants the sign-in on https://192.0.2.7.",
          ),
          (
            json!({"response_type":"REDIRECT"}),
            |error| matches!(error, SignInError::AnotherAddress(urls) if urls.is_empty()),
          ),
          (json!({"response_type":PASSWORD}), |error| {
            matches!(error, SignInError::Connection(Error::Protocol(_)))
          }),
          (json!(PASSWORD), |error| {
            matches!(error, SignInError::Connection(Error::Protocol(_)))
          }),
        ];
        for (answer, is_expected) in cases {
          let nas = server(NEWEST, false).await;
          let reply = answer.clone();
          nas.on("auth.login_ex", move |_| stand_in::Answer::Result(reply.clone()));
          let error = start(&nas, PASSWORD, None).await.unwrap_err();
          assert!(is_expected(&error), "{answer}: {error}");
          assert_secret(&error);
          assert_secret(&error.to_string());
          assert_eq!(nas.script().received.len(), 1);
          assert_eq!(nas.script().paths.len(), 1);
        }
      }

      #[tokio::test]
      async fn it_reports_a_server_that_does_not_answer_well() {
        let nas = server(NEWEST, false).await;
        nas.script().versions.insert(NEWEST, StatusCode::BAD_GATEWAY);
        let error = start(&nas, PASSWORD, None).await.unwrap_err();
        assert!(
          matches!(error, SignInError::Connection(Error::Status(StatusCode::BAD_GATEWAY))),
          "{error}"
        );
        nas.script().versions.insert(NEWEST, StatusCode::OK);
        nas.on("auth.me", |_| stand_in::Answer::Result(json!({"pw_name":""})));
        let error = start(&nas, PASSWORD, None).await.unwrap_err();
        assert!(matches!(error, SignInError::Connection(Error::Protocol(_))), "{error}");
      }

      #[tokio::test]
      async fn it_sends_no_password_over_http() {
        let nas = server(NEWEST, false).await;
        nas.script().certificate = None;
        let host = Target::new("nas", &format!("http://{}", nas.address), SourceType::TrueNas);
        let error = SignIn::start(&host, OWNER, Zeroizing::new(PASSWORD.into()), None)
          .await
          .unwrap_err();
        assert!(matches!(error, SignInError::PlainHttp), "{error}");
        assert!(nas.script().paths.is_empty());
      }

      #[tokio::test]
      async fn it_sends_no_password_to_another_certificate() {
        let nas = server(NEWEST, false).await;
        let shown = nas.script().certificate.clone().unwrap();
        let error = start(&nas, PASSWORD, Some("saved".into())).await.unwrap_err();
        assert_changed(&error, "saved", &shown);

        // Even one that this computer trusts, because Mako saved another.
        let trusted = stand_in::Authority::generate().sign();
        nas.script().certificate = Some(trusted.clone());
        let error = start(&nas, PASSWORD, Some("saved".into())).await.unwrap_err();
        assert_changed(&error, "saved", &trusted);
        assert!(nas.script().received.is_empty());

        let Step::Done(session) = start(&nas, PASSWORD, Some(trusted.fingerprint())).await.unwrap() else {
          panic!("TrueNAS asked for a code");
        };
        assert_eq!(session.certificate(), trusted.fingerprint());
      }

      #[tokio::test]
      async fn it_shows_no_error_that_repeats_the_request() {
        let nas = server(NEWEST, false).await;
        nas.on("auth.login_ex", |request| {
          stand_in::Answer::Error(json!({
            "code":-32602,"message":request.to_string(),
            "data":{"error":22,"reason":request.to_string(),"trace":{"formatted":request.to_string()}}
          }))
        });
        let error = start(&nas, PASSWORD, None).await.unwrap_err();
        assert_secret(&error);
        assert_secret(&error.to_string());
      }

      #[tokio::test]
      async fn it_signs_in_with_a_password() {
        for version in [OLDER, NEWEST] {
          let nas = server(version, false).await;
          let step = start(&nas, PASSWORD, None).await.unwrap();
          assert_secret(&step);
          let Step::Done(session) = step else {
            panic!("TrueNAS asked for a code");
          };
          assert_eq!(session.owner(), OWNER);
          let shown = nas.script().certificate.as_ref().map(Certificate::fingerprint);
          assert_eq!(Some(session.certificate()), shown.as_deref());
        }
      }
    }
  }
}
