//! The parts that let a person approve one Mako on an agent, and that let this Mako show later that it is the one.
//!
//! Somebody in between has a connection to each side and sees every message. So the order of the messages matters: the
//! Mako sends the `commitment` of its `Introduction`, the agent answers with a random number, and only then does the Mako
//! send the introduction. Nobody can pick a number that makes two codes match, since each side fixed its own before it
//! learned the other.

use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use getset::Getters;
use ring::{
  digest::{SHA256, digest},
  rand::{SecureRandom, SystemRandom},
  signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Five bits for each character. There is no I, L, O or U, which are easy to misread.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const KEY_PREFIX: &str = "mako-key1-";
const NAME_LIMIT: usize = 64;

/// Why a part of an approval is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ApprovalError {
  #[error("these are not the bytes of an approval")]
  Bytes,
  #[error("this is not a code")]
  Code,
  #[error("this is not the ID of an approval")]
  Id,
  #[error("this is not the key of a Mako")]
  Key,
  #[error("the system gave no random numbers")]
  Random,
}

/// The ID of one approval, as a person types it in a command.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct ApprovalId(u32);

impl ApprovalId {
  pub fn random() -> Result<Self, ApprovalError> {
    random().map(|bytes| Self(u32::from_be_bytes(bytes)))
  }
}

impl fmt::Display for ApprovalId {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(formatter, "{:08x}", self.0)
  }
}

impl From<ApprovalId> for String {
  fn from(id: ApprovalId) -> Self {
    id.to_string()
  }
}

impl FromStr for ApprovalId {
  type Err = ApprovalError;

  fn from_str(source: &str) -> Result<Self, Self::Err> {
    Ok(Self(u32::from_be_bytes(unhex(source).ok_or(ApprovalError::Id)?)))
  }
}

impl TryFrom<String> for ApprovalId {
  type Error = ApprovalError;

  fn try_from(source: String) -> Result<Self, Self::Error> {
    source.parse()
  }
}

/// So many bytes, as hex digits in a message.
#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct Bytes<const N: usize>([u8; N]);

impl<const N: usize> Bytes<N> {
  pub fn random() -> Result<Self, ApprovalError> {
    random().map(Self)
  }
}

impl<const N: usize> AsRef<[u8]> for Bytes<N> {
  fn as_ref(&self) -> &[u8] {
    &self.0
  }
}

impl<const N: usize> fmt::Debug for Bytes<N> {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    fmt::Display::fmt(self, formatter)
  }
}

impl<const N: usize> fmt::Display for Bytes<N> {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    self.0.iter().try_for_each(|byte| write!(formatter, "{byte:02x}"))
  }
}

impl<const N: usize> From<[u8; N]> for Bytes<N> {
  fn from(bytes: [u8; N]) -> Self {
    Self(bytes)
  }
}

impl<const N: usize> From<Bytes<N>> for String {
  fn from(bytes: Bytes<N>) -> Self {
    bytes.to_string()
  }
}

impl<const N: usize> TryFrom<String> for Bytes<N> {
  type Error = ApprovalError;

  fn try_from(source: String) -> Result<Self, Self::Error> {
    unhex(&source).map(Self).ok_or(ApprovalError::Bytes)
  }
}

/// What Mako and the host both show, for a person to compare. It holds 40 bits.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct Code([u8; 8]);

impl fmt::Display for Code {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    for (index, character) in self.0.iter().enumerate() {
      if index == 4 {
        formatter.write_str("-")?;
      }
      write!(formatter, "{}", char::from(*character))?;
    }
    Ok(())
  }
}

impl From<Code> for String {
  fn from(code: Code) -> Self {
    code.to_string()
  }
}

impl FromStr for Code {
  type Err = ApprovalError;

  /// Reads a code as a person types it: with small letters, spaces and O, I or L for the digits they look like.
  fn from_str(source: &str) -> Result<Self, Self::Err> {
    let typed: Vec<u8> = source
      .chars()
      .filter(|character| !character.is_whitespace())
      .map(|character| match character.to_ascii_uppercase() {
        'O' => b'0',
        'I' | 'L' => b'1',
        // No code holds a zero byte.
        other => u8::try_from(other).unwrap_or_default(),
      })
      .collect();
    let characters = match &typed[..] {
      [first @ .., b'-', _, _, _, _] if first.len() == 4 => [first, &typed[5..]].concat(),
      _ => typed,
    };
    <[u8; 8]>::try_from(characters)
      .ok()
      .filter(|code| code.iter().all(|character| ALPHABET.contains(character)))
      .map(Self)
      .ok_or(ApprovalError::Code)
  }
}

impl TryFrom<String> for Code {
  type Error = ApprovalError;

  fn try_from(source: String) -> Result<Self, Self::Error> {
    source.parse()
  }
}

/// All that a Mako says about itself when it asks for approval.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct Introduction {
  key: PublicKey,
  /// The name that the Mako gives itself. Clean it with `clean_name` before you show it.
  name: String,
  random: Bytes<32>,
}

impl Introduction {
  /// An introduction for one request, with a random number that nothing else uses.
  pub fn new(key: PublicKey, name: &str) -> Result<Self, ApprovalError> {
    Ok(Self {
      key,
      name: clean_name(name),
      random: Bytes::random()?,
    })
  }

  /// The code for this Mako and the agent with this certificate, as `fingerprint` gives it, and this random number.
  pub fn code(&self, certificate: &str, random: &Bytes<32>) -> Code {
    let digest = hash(
      "mako approval code 1",
      &[
        certificate.as_bytes(),
        &self.key.0.0,
        self.name.as_bytes(),
        &random.0,
        &self.random.0,
      ],
    );
    let bits = digest.0[..5]
      .iter()
      .fold(0_u64, |bits, byte| (bits << 8) | u64::from(*byte));
    Code(std::array::from_fn(|index| {
      ALPHABET[(bits >> (35 - 5 * index)) as usize & 31]
    }))
  }

  /// The hash that fixes this introduction and shows nothing of it.
  pub fn commitment(&self) -> Bytes<32> {
    hash(
      "mako approval commitment 1",
      &[&self.key.0.0, self.name.as_bytes(), &self.random.0],
    )
  }
}

/// The key that proves which Mako this is.
#[derive(Clone)]
pub struct Key {
  public: PublicKey,
  seed: Zeroizing<[u8; 32]>,
}

impl Key {
  pub fn random() -> Result<Self, ApprovalError> {
    let mut seed = Zeroizing::new([0; 32]);
    SystemRandom::new()
      .fill(&mut *seed)
      .map_err(|_| ApprovalError::Random)?;
    let mut public = [0; 32];
    public.copy_from_slice(pair(&seed)?.public_key().as_ref());
    Ok(Self {
      public: PublicKey(Bytes(public)),
      seed,
    })
  }

  /// Proves that this key is at this end of a connection. The bytes must belong to that connection alone.
  pub fn prove(&self, purpose: Purpose, connection: &[u8; 32]) -> Result<Bytes<64>, ApprovalError> {
    let signature = pair(&self.seed)?.sign(&hash(purpose.label(), &[connection]).0);
    signature.as_ref().try_into().map(Bytes).map_err(|_| ApprovalError::Key)
  }

  pub const fn public(&self) -> &PublicKey {
    &self.public
  }

  /// The whole key as text for a keyring.
  pub fn to_text(&self) -> Zeroizing<String> {
    let bytes = Zeroizing::new([*self.seed, self.public.0.0].concat());
    let mut text = Zeroizing::new(String::with_capacity(KEY_PREFIX.len() + 86));
    text.push_str(KEY_PREFIX);
    URL_SAFE_NO_PAD.encode_string(&*bytes, &mut text);
    text
  }
}

impl fmt::Debug for Key {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(formatter, "Key({})", self.public.0)
  }
}

impl FromStr for Key {
  type Err = ApprovalError;

  fn from_str(source: &str) -> Result<Self, Self::Err> {
    let encoded = source.trim().strip_prefix(KEY_PREFIX).ok_or(ApprovalError::Key)?;
    let mut bytes = Zeroizing::new([0; 66]);
    let length = URL_SAFE_NO_PAD
      .decode_slice(encoded, &mut *bytes)
      .map_err(|_| ApprovalError::Key)?;
    if length != 64 {
      return Err(ApprovalError::Key);
    }
    let mut key = Self {
      public: PublicKey(Bytes([0; 32])),
      seed: Zeroizing::new([0; 32]),
    };
    key.seed.copy_from_slice(&bytes[..32]);
    key.public.0.0.copy_from_slice(&bytes[32..64]);
    Ed25519KeyPair::from_seed_and_public_key(&*key.seed, &key.public.0.0).map_err(|_| ApprovalError::Key)?;
    Ok(key)
  }
}

/// What Mako keeps of an agent that approved it. None of it is a secret.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct KnownAgent {
  /// The `fingerprint` of the agent's certificate.
  pub certificate: Bytes<32>,
  /// The ID that the approval has on the agent.
  pub id: ApprovalId,
  /// The `id` of the key that the agent approved.
  pub key: Bytes<32>,
}

/// The half of a key that everybody may know.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct PublicKey(Bytes<32>);

impl PublicKey {
  /// A name for this key that stays the same.
  pub fn id(&self) -> Bytes<32> {
    hash("mako key id 1", &[&self.0.0])
  }

  /// Whether this proof was made with this key, for this purpose and this connection.
  pub fn is_proven(&self, purpose: Purpose, connection: &[u8; 32], proof: &Bytes<64>) -> bool {
    UnparsedPublicKey::new(&ED25519, self.0.0)
      .verify(&hash(purpose.label(), &[connection]).0, &proof.0)
      .is_ok()
  }
}

/// What a proof is for. One for the first can never pass for the second.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
  /// To ask for approval.
  Ask,
  /// To connect as a Mako that is approved.
  Connect,
}

impl Purpose {
  const fn label(self) -> &'static str {
    match self {
      Self::Ask => "mako approval proof to ask 1",
      Self::Connect => "mako approval proof to connect 1",
    }
  }
}

/// Makes one line of text that is safe to show from what a stranger sent, with at most so many characters.
pub fn clean(text: &str, limit: usize) -> String {
  let shown: String = text
    .chars()
    .map(|character| if character.is_whitespace() { ' ' } else { character })
    .filter(|character| !character.is_control() && !is_hidden(*character))
    .collect();
  let line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
  line.chars().take(limit).collect::<String>().trim_end().to_owned()
}

/// Makes the name that a Mako gives itself safe to show.
pub fn clean_name(name: &str) -> String {
  let name = clean(name, NAME_LIMIT);
  if name.is_empty() { "unnamed".into() } else { name }
}

/// Hashes the parts with their lengths, so that no other parts give the same bytes.
pub(crate) fn hash(label: &str, parts: &[&[u8]]) -> Bytes<32> {
  let mut bytes = Vec::new();
  for part in [label.as_bytes()].iter().chain(parts) {
    bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
    bytes.extend_from_slice(part);
  }
  let mut hash = [0; 32];
  hash.copy_from_slice(digest(&SHA256, &bytes).as_ref());
  Bytes(hash)
}

/// Whether a character shows nothing itself, such as one that turns the direction of the text after it.
pub(crate) const fn is_hidden(character: char) -> bool {
  matches!(
    character,
    '\u{ad}'
      | '\u{34f}'
      | '\u{61c}'
      | '\u{115f}'..='\u{1160}'
      | '\u{180e}'
      | '\u{200b}'..='\u{200f}'
      | '\u{2028}'..='\u{202e}'
      | '\u{2060}'..='\u{206f}'
      | '\u{3164}'
      | '\u{feff}'
      | '\u{ffa0}'
      | '\u{fff9}'..='\u{fffb}'
      | '\u{e0000}'..='\u{e007f}'
  )
}

/// The pair lives only while it signs, since `ring` does not clear it.
fn pair(seed: &[u8; 32]) -> Result<Ed25519KeyPair, ApprovalError> {
  Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| ApprovalError::Key)
}

fn random<const N: usize>() -> Result<[u8; N], ApprovalError> {
  let mut bytes = [0; N];
  SystemRandom::new()
    .fill(&mut bytes)
    .map_err(|_| ApprovalError::Random)?;
  Ok(bytes)
}

fn unhex<const N: usize>(source: &str) -> Option<[u8; N]> {
  let digit = |digit: u8| match digit {
    b'0'..=b'9' => Some(digit - b'0'),
    b'a'..=b'f' => Some(digit - b'a' + 10),
    _ => None,
  };
  let source = source.as_bytes();
  if source.len() != 2 * N {
    return None;
  }
  let mut bytes = [0; N];
  for (byte, pair) in bytes.iter_mut().zip(source.as_chunks::<2>().0) {
    *byte = digit(pair[0])? << 4 | digit(pair[1])?;
  }
  Some(bytes)
}

#[cfg(test)]
mod tests {
  use super::*;

  const CONNECTION: [u8; 32] = [5; 32];

  fn introduction() -> Introduction {
    Introduction {
      key: *key().public(),
      name: "aaron-desk".into(),
      random: Bytes([2; 32]),
    }
  }

  fn key() -> Key {
    key_of([7; 32])
  }

  fn key_of(seed: [u8; 32]) -> Key {
    let mut key = Key::random().unwrap();
    key.seed = Zeroizing::new(seed);
    let pair = pair(&key.seed).unwrap();
    key.public.0.0.copy_from_slice(pair.public_key().as_ref());
    key
  }

  mod approval_id {
    use super::*;

    /// Texts that are no ID.
    const WRONG: [&str; 8] = [
      "",
      "3fa9c21",
      "3fa9c21e0",
      "3FA9C21E",
      "+fa9c21e",
      " fa9c21e",
      "3fa9; ls",
      "éééé",
    ];

    mod deserialize {
      use super::*;

      #[test]
      fn it_refuses_what_is_no_id() {
        for wrong in WRONG {
          assert!(serde_json::from_value::<ApprovalId>(wrong.into()).is_err(), "{wrong}");
        }
      }
    }

    mod from_str {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_eight_small_hex_digits_and_nothing_else() {
        for id in ["3fa9c21e", "00000000"] {
          assert_eq!(id.parse::<ApprovalId>().unwrap().to_string(), id);
        }
        let random = ApprovalId::random().unwrap();
        assert_eq!(random.to_string().parse(), Ok(random));
        for wrong in WRONG {
          assert!(wrong.parse::<ApprovalId>().is_err(), "{wrong}");
        }
      }
    }
  }

  mod clean_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_an_empty_name_a_stand_in() {
      for name in ["", " \n", "\u{202e}\u{200b}", "\u{1b}\u{7}"] {
        assert_eq!(clean_name(name), "unnamed", "{name:?}");
      }
    }

    #[test]
    fn it_leaves_one_short_line_that_cannot_change_a_terminal() {
      assert_eq!(clean_name("Zoë's desk 机"), "Zoë's desk 机");
      assert_eq!(
        clean_name("a\u{1b}[2J\u{9b}1m\r\nb\t  \u{202e}c\u{2066}\u{85}d"),
        "a[2J1m b c d"
      );
      assert_eq!(clean_name(&"é".repeat(100)), "é".repeat(64));
    }
  }

  mod code {
    use super::*;

    mod from_str {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_what_a_person_types() {
        let code: Code = "7KQM-2XRD".parse().unwrap();
        assert_eq!(code.to_string(), "7KQM-2XRD");
        for typed in ["7kqm2xrd", " 7KQM 2XRD\n", "7 k q m - 2 x r d"] {
          assert_eq!(typed.parse(), Ok(code), "{typed}");
        }
        assert_eq!("OoIi-Ll01".parse::<Code>().unwrap().to_string(), "0011-1101");
      }

      #[test]
      fn it_refuses_anything_else() {
        for typed in [
          "",
          "hello",
          "7KQM-2XRU",
          "7KQM-2XR",
          "7KQM-2XRDD",
          "7KQ-M2XRD",
          "7KQM--2XRD",
          "-7KQM2XRD",
          "7KQM_2XRD",
          "7KQM-2XRé",
        ] {
          assert!(typed.parse::<Code>().is_err(), "{typed}");
        }
      }
    }
  }

  mod hash {
    use pretty_assertions::assert_ne;

    use super::*;

    #[test]
    fn it_tells_where_one_part_ends() {
      let hashes = [
        hash("a", &[b"bc"]),
        hash("ab", &[b"c"]),
        hash("a", &[b"b", b"c"]),
        hash("a", &[b"bc", b""]),
      ];
      for (index, one) in hashes.iter().enumerate() {
        for other in &hashes[index + 1..] {
          assert_ne!(one, other);
        }
      }
    }
  }

  mod introduction {
    use super::*;

    mod code {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_depends_on_each_part() {
        let (mako, agent) = (introduction(), Bytes([3; 32]));
        let code = mako.code("aa", &agent);
        let another = |change: fn(&mut Introduction)| {
          let mut mako = mako.clone();
          change(&mut mako);
          mako.code("aa", &agent)
        };
        assert_eq!(code.to_string(), "1S83-WXY7");
        let changed = [
          mako.code("ab", &agent),
          mako.code("aa", &Bytes([4; 32])),
          another(|mako| mako.key = *key_of([8; 32]).public()),
          another(|mako| mako.name.push('s')),
          another(|mako| mako.random = Bytes([4; 32])),
        ];
        assert_eq!(
          changed.map(|code| code.to_string()),
          ["1V5J-787Z", "N2JX-7WGF", "EARD-D3ZQ", "517N-63MH", "377T-XEGA"]
        );
      }

      /// An older version would show another code if this changed.
      #[test]
      fn it_stays_the_same_in_later_versions() {
        let code = introduction().code("aa", &Bytes([3; 32]));
        assert_eq!(code.to_string(), "1S83-WXY7");
      }
    }

    mod commitment {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_fits_no_other_introduction() {
        let commitment = introduction().commitment();
        for change in [
          |mako: &mut Introduction| mako.key = *Key::random().unwrap().public(),
          |mako: &mut Introduction| mako.name.push('s'),
          |mako: &mut Introduction| mako.random = Bytes([4; 32]),
        ] {
          let mut mako = introduction();
          change(&mut mako);
          assert_ne!(mako.commitment(), commitment);
        }
      }

      #[test]
      fn it_stays_the_same_in_later_versions() {
        assert_eq!(
          introduction().commitment().to_string(),
          "37fff334bc7bbc27cfa2eb736b8dc60a39cf6d7da6894f3e23caee76d03b1c54"
        );
      }
    }

    mod new {
      use super::*;

      #[test]
      fn it_takes_a_new_random_number_each_time() {
        let one = || *Introduction::new(*key().public(), "desk").unwrap().random();
        assert_ne!(one(), one());
      }
    }
  }

  mod key {
    use super::*;

    mod fmt {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_hides_the_secret_half() {
        let key = key();
        assert_eq!(format!("{key:?}"), format!("Key({})", key.public.0));
      }
    }

    mod from_str {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_the_key_it_wrote() {
        let key = Key::random().unwrap();
        let read: Key = format!(" {}\n", *key.to_text()).parse().unwrap();
        assert_eq!((read.public, *read.seed), (key.public, *key.seed));
      }

      #[test]
      fn it_refuses_a_cut_off_foreign_or_mixed_key() {
        let text = key().to_text();
        let mut mixed = key();
        mixed.public = *Key::random().unwrap().public();
        let token = crate::Token::new([7; 32], b"certificate").to_string();
        for wrong in [
          "",
          KEY_PREFIX,
          &text[..text.len() - 4],
          &text[10..],
          &token,
          &mixed.to_text(),
        ] {
          assert!(wrong.parse::<Key>().is_err());
        }
        assert!(format!("{}AAAA", *text).parse::<Key>().is_err());
      }
    }

    mod random {
      use super::*;

      #[test]
      fn it_makes_another_key_each_time() {
        let id = || Key::random().unwrap().public.id();
        assert_ne!(id(), id());
      }
    }
  }

  mod public_key {
    use super::*;

    mod id {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_stays_the_same_in_later_versions() {
        assert_eq!(
          key().public().id().to_string(),
          "248018f3d2665c0273909e277bfd13d4043b8743e5b4afc0fcbbfbfcc2408213"
        );
      }
    }

    mod is_proven {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_a_proof_for_one_key_connection_and_purpose_alone() {
        let key = key();
        for (purpose, other) in [(Purpose::Ask, Purpose::Connect), (Purpose::Connect, Purpose::Ask)] {
          let proof = key.prove(purpose, &CONNECTION).unwrap();
          assert!(key.public().is_proven(purpose, &CONNECTION, &proof));
          assert!(!key.public().is_proven(other, &CONNECTION, &proof));
          assert!(!key.public().is_proven(purpose, &[6; 32], &proof));
          assert!(!Key::random().unwrap().public().is_proven(purpose, &CONNECTION, &proof));
        }
      }

      #[test]
      fn it_takes_the_proofs_of_older_versions() {
        let proofs = [Purpose::Ask, Purpose::Connect].map(|purpose| key().prove(purpose, &CONNECTION).unwrap());
        assert_eq!(
          proofs.map(|proof| proof.to_string()),
          [
            "69e093451e0d71e623fe81a92ecd0902200c8369c97d19da43f2e5d7e29e91db285081b0619c554672f5d6613e7a40a8c32cd91e167cafd06c5ef7ca2f40490a",
            "0181fc090422f53ccc006a99132a4546c1c0617526d6aa140144cbfa5d4e6414244a1a37a1715617bf832149a1d62fb8f13554b1858aea307989bdfa22d75007"
          ]
        );
      }
    }
  }
}
