//! The login of TrueNAS 27, which proves that Mako has a key and never sends it. RFC 5802 describes the messages, and
//! `docs/source/accounts/scram_authentication.rst` in the TrueNAS middleware says what TrueNAS puts in them.

use std::num::NonZeroU32;

use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
  digest, hmac, pbkdf2,
  rand::{SecureRandom, SystemRandom},
};
use serde_json::json;
use zeroize::Zeroizing;

use super::client::Client;
use crate::Error;

const BROKEN: Error = Error::Login("TrueNAS sent an answer that Mako cannot read");
const LARGEST_MESSAGE: usize = 8192;
const MOST_ITERATIONS: u32 = 1_000_000;

struct Exchange {
  nonce: [u8; 32],
  secret: Zeroizing<String>,
  /// The first message without its header, which the proof covers.
  start: String,
}

impl Exchange {
  fn new(owner: &str, key: &str, nonce: [u8; 32]) -> Result<Self, Error> {
    let (number, secret) = key
      .split_once('-')
      .filter(|(number, secret)| {
        !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit()) && !secret.is_empty()
      })
      .ok_or(Error::KeyFormat)?;
    let owner = owner.replace('=', "=3D").replace(',', "=2C");
    Ok(Self {
      nonce,
      secret: Zeroizing::new(secret.to_owned()),
      start: format!("n={owner}:{number},r={}", STANDARD.encode(nonce)),
    })
  }

  /// Answers the challenge, and says what TrueNAS must send back.
  fn answer(&self, challenge: &str) -> Result<(String, Proof), Error> {
    let mut fields = challenge.split(',');
    let mut field = |name: &str| fields.next().and_then(|field| field.strip_prefix(name));
    let (Some(nonce), Some(salt), Some(iterations)) = (field("r="), field("s="), field("i=")) else {
      return Err(BROKEN);
    };
    if !self.is_continued_by(nonce) {
      return Err(Error::Login("TrueNAS answered another login"));
    }
    let salt = STANDARD
      .decode(salt)
      .ok()
      .filter(|salt| !salt.is_empty())
      .ok_or(BROKEN)?;
    let iterations = iterations
      .parse()
      .ok()
      .and_then(NonZeroU32::new)
      .filter(|iterations| iterations.get() <= MOST_ITERATIONS)
      .ok_or(BROKEN)?;
    let mut salted = Zeroizing::new([0; digest::SHA512_OUTPUT_LEN]);
    pbkdf2::derive(
      pbkdf2::PBKDF2_HMAC_SHA512,
      iterations,
      &salt,
      self.secret.as_bytes(),
      &mut *salted,
    );
    let salted = hmac::Key::new(hmac::HMAC_SHA512, &*salted);
    let client_key = hmac::sign(&salted, b"Client Key");
    let stored_key = digest::digest(&digest::SHA512, client_key.as_ref());
    let last = format!("c=biws,r={nonce}");
    let signed = format!("{},{challenge},{last}", self.start);
    let signature = hmac::sign(
      &hmac::Key::new(hmac::HMAC_SHA512, stored_key.as_ref()),
      signed.as_bytes(),
    );
    let proof: Vec<u8> = client_key
      .as_ref()
      .iter()
      .zip(signature.as_ref())
      .map(|(key, signature)| key ^ signature)
      .collect();
    let server_key = hmac::sign(&salted, b"Server Key");
    let proof_of_server = Proof {
      key: hmac::Key::new(hmac::HMAC_SHA512, server_key.as_ref()),
      signed,
    };
    Ok((format!("{last},p={}", STANDARD.encode(proof)), proof_of_server))
  }

  fn first(&self) -> String {
    format!("n,,{}", self.start)
  }

  /// Whether TrueNAS added to Mako's nonce. It may join the two texts, or the bytes that they stand for.
  fn is_continued_by(&self, nonce: &str) -> bool {
    let is_longer = |nonce: &[u8], own: &[u8]| nonce.starts_with(own) && nonce.len() > own.len();
    is_longer(nonce.as_bytes(), STANDARD.encode(self.nonce).as_bytes())
      || STANDARD.decode(nonce).is_ok_and(|nonce| is_longer(&nonce, &self.nonce))
  }
}

/// What only a server that knows the key can sign.
struct Proof {
  key: hmac::Key,
  signed: String,
}

impl Proof {
  fn check(&self, message: &str) -> Result<(), Error> {
    message
      .split(',')
      .next()
      .and_then(|field| field.strip_prefix("v="))
      .and_then(|signature| STANDARD.decode(signature).ok())
      .filter(|signature| hmac::verify(&self.key, self.signed.as_bytes(), signature).is_ok())
      .map(|_| ())
      .ok_or(Error::Login("TrueNAS did not prove that it knows this key"))
  }
}

/// Logs in with a key, and checks that TrueNAS knows that key too. No failure here may lead to a login that sends it.
pub async fn login(client: &mut Client, owner: &str, key: &str) -> Result<(), Error> {
  let mut nonce = [0; 32];
  SystemRandom::new()
    .fill(&mut nonce)
    .map_err(|_| Error::Login("this computer gave no random numbers"))?;
  let exchange = Exchange::new(owner, key, nonce)?;
  let challenge = send(
    client,
    "CLIENT_FIRST_MESSAGE",
    exchange.first(),
    "SERVER_FIRST_RESPONSE",
  )
  .await?;
  // The key takes many rounds to work out, which would hold up every other host.
  let (last, proof) = tokio::task::spawn_blocking(move || exchange.answer(&challenge))
    .await
    .map_err(|_| Error::Login("Mako could not work out the answer"))??;
  let signature = send(client, "CLIENT_FINAL_MESSAGE", last, "SERVER_FINAL_RESPONSE").await?;
  proof.check(&signature)
}

async fn send(client: &mut Client, kind: &str, message: String, expected: &str) -> Result<String, Error> {
  let step = json!([{"mechanism":"SCRAM","scram_type":kind,"rfc_str":message}]);
  let answer = client.call("auth.login_ex", step).await?;
  match answer["response_type"].as_str() {
    Some("AUTH_ERR" | "EXPIRED") => return Err(Error::RefusedKey),
    Some("DENIED") => return Err(Error::Login("the owner of this key may not use the TrueNAS API")),
    Some("SCRAM_RESPONSE") if answer["scram_type"] == expected => {}
    _ => return Err(BROKEN),
  }
  answer["rfc_str"]
    .as_str()
    .filter(|message| message.len() <= LARGEST_MESSAGE)
    .map(ToOwned::to_owned)
    .ok_or(BROKEN)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod exchange {
    use super::*;

    const NONCE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn exchange() -> Exchange {
      Exchange::new("sam=a,b", "7-Secret64", std::array::from_fn(|index| index as u8)).unwrap()
    }

    mod answer {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_refuses_a_broken_challenge() {
        for rest in [
          "",
          ",s=c2FsdA==",
          ",s=c2FsdA==,i=",
          ",s=c2FsdA==,i=0",
          ",s=c2FsdA==,i=1000001",
          ",s=c2FsdA==,i=99999999999",
          ",s=c2FsdA==,i=-1",
          ",s=,i=1",
          ",s=!,i=1",
          ",i=1,s=c2FsdA==",
        ] {
          let challenge = format!("r={NONCE}more{rest}");
          assert!(exchange().answer(&challenge).is_err(), "{rest}");
        }
      }

      #[test]
      fn it_sends_what_another_program_works_out() {
        // From Python's hashlib and hmac.
        let theirs = "ZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7fH1+f4CBgoM=";
        let exchange = exchange();
        assert_eq!(exchange.first(), format!("n,,n=sam=3Da=2Cb:7,r={NONCE}"));
        let challenge = format!("r={NONCE}{theirs},s=MjM0NTY3ODk6Ozw9Pj9AQQ==,i=5000");
        let (last, proof) = exchange.answer(&challenge).unwrap();
        assert_eq!(
          last,
          format!(
            "c=biws,r={NONCE}{theirs},\
             p=GgvTUPidNv6vRZIJt+Af1oJlgGZSK4zBlbjCvAPwf9VEifAQxK8wlReuqwIHaxApSpR6AZmEdOllI1LTNgEBjg=="
          )
        );
        let signature = "8Xtzhy0ZuSwuJmG/lJcxw4qLaFMKSb+H5jr9Y3Pg/wr6f/2LUj3pKBhlxILI0a4KIifXOfjc4f0QTyWdHMIC4g==";
        proof.check(&format!("v={signature}")).unwrap();
        for wrong in ["", "v=", "v=AAAA", "v=!", "e=invalid-proof", signature] {
          assert!(proof.check(wrong).is_err(), "{wrong}");
        }
      }

      #[test]
      fn it_takes_a_nonce_that_goes_on_from_its_own() {
        let own = exchange().nonce;
        let joined = STANDARD.encode([&own[..], &[9; 32]].concat());
        for (nonce, is_good) in [
          (format!("{NONCE}more"), true),
          (joined, true),
          (NONCE.to_owned(), false),
          (NONCE[..20].to_owned(), false),
          (STANDARD.encode(&own[..31]), false),
          (STANDARD.encode([9; 64]), false),
          (String::new(), false),
        ] {
          let challenge = format!("r={nonce},s=c2FsdA==,i=1");
          assert_eq!(exchange().answer(&challenge).is_ok(), is_good, "{nonce}");
        }
      }
    }

    mod new {
      use super::*;

      #[test]
      fn it_needs_a_key_with_a_number() {
        for key in ["", "-", "secret", "-secret", "7-", "a7-secret", "7secret"] {
          let error = Exchange::new("sam", key, [0; 32]).err().unwrap();
          assert!(matches!(error, Error::KeyFormat) && error.stop().is_some(), "{key}");
        }
      }
    }
  }
}
