use std::fmt;

use serde::{Deserialize, Serialize};

use super::{Item, ItemId, Named};

/// How many characters a name has at most.
pub const NAME: usize = 100;

/// What is wrong with one field. It never repeats what was typed, since that can be a secret.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, thiserror::Error)]
#[error("{field}: {problem}")]
pub struct CheckError {
  pub field: Field,
  pub problem: Problem,
}

impl CheckError {
  pub const fn new(field: Field, problem: Problem) -> Self {
    Self {
      field,
      problem,
    }
  }
}

/// A field of a form, by which a screen finds the place for an error.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
  /// The address of a host, of a destination, or of the service that hears that the watcher is alive.
  Address,
  Certificate,
  /// The name of the header that a webhook gets.
  HeaderName,
  HeaderValue,
  Key,
  KeyOwner,
  Limit,
  /// The list itself, when it is full.
  List,
  Minutes,
  Name,
  Starter,
}

impl fmt::Display for Field {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(match self {
      Self::Address => "address",
      Self::Certificate => "certificate",
      Self::HeaderName => "header name",
      Self::HeaderValue => "header value",
      Self::Key => "key",
      Self::KeyOwner => "owner of the key",
      Self::Limit => "limit",
      Self::List => "list",
      Self::Minutes => "minutes",
      Self::Name => "name",
      Self::Starter => "starter rule",
    })
  }
}

/// The numbers that a field takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
  /// How many decimals a person may type.
  pub decimals: usize,
  pub highest: f64,
  pub lowest: f64,
}

impl Limits {
  pub const CELSIUS: Self = Self {
    // `Temperature::limit_to_celsius` gives so many.
    decimals: 3,
    highest: 150.0,
    lowest: 1.0,
  };
  /// How long a value has to stay over its limit: a minute to a day.
  pub const MINUTES: Self = Self::whole(1.0, 1440.0);
  pub const PERCENT: Self = Self::whole(1.0, 99.0);

  pub const fn whole(lowest: f64, highest: f64) -> Self {
    Self {
      decimals: 0,
      highest,
      lowest,
    }
  }

  pub fn check(&self, number: f64) -> Result<(), Problem> {
    if !number.is_finite() {
      return Err(Problem::NotANumber);
    }
    if number < self.lowest {
      return Err(Problem::TooLow {
        lowest: self.lowest,
      });
    }
    if number > self.highest {
      return Err(Problem::TooHigh {
        highest: self.highest,
      });
    }
    // The nearest number with so few decimals has to be this one. A product would not do, since 0.7 * 10 is no 7.
    let places = self.decimals;
    if format!("{number:.places$}").parse() != Ok(number) {
      return Err(Problem::TooManyDecimals {
        most: places,
      });
    }
    Ok(())
  }

  /// Reads what a person typed.
  pub fn parse(&self, text: &str) -> Result<f64, Problem> {
    let text = text.trim();
    if text.is_empty() {
      return Err(Problem::Missing);
    }
    // Rust also reads "inf", "nan" and "1e3", which nobody means here.
    let is_plain = |character: char| character.is_ascii_digit() || matches!(character, '.' | '-' | '+');
    if !text.chars().all(is_plain) {
      return Err(Problem::NotANumber);
    }
    let number: f64 = text.parse().map_err(|_| Problem::NotANumber)?;
    self.check(number)?;
    Ok(number)
  }
}

/// What is wrong, with what is expected instead.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
  #[error("it holds a control character")]
  ControlCharacter,
  #[error("the number or the code at its end is missing")]
  CutShort,
  #[error("there are {most} already, which is the most")]
  Full { most: usize },
  #[error("nothing is there")]
  Missing,
  #[error("the number of the project is missing at its end")]
  NoProject,
  #[error("this is not a number")]
  NotANumber,
  #[error("this is not the address of a Discord webhook")]
  NotDiscord,
  #[error("this is not a DSN")]
  NotDsn,
  #[error("it must start with http:// or https://")]
  NotWeb,
  /// A TrueNAS host and Discord get a key, which others on the network could read.
  #[error("a key may not go over http, so use https")]
  PlainHttp,
  #[error("Mako sets this header itself")]
  ReservedHeader,
  #[error("it cannot hold a space")]
  Space,
  #[error("another one has this already")]
  Taken,
  #[error("the highest is {highest}")]
  TooHigh { highest: f64 },
  #[error("it has {length} characters, and the most is {most}")]
  TooLong { length: usize, most: usize },
  #[error("the lowest is {lowest}")]
  TooLow { lowest: f64 },
  #[error("it takes {most} decimals at most")]
  TooManyDecimals { most: usize },
  #[error("this is not an address that works here")]
  WrongAddress,
  #[error("this is not the fingerprint of a certificate")]
  WrongCertificate,
  #[error("it holds a character that a header name cannot have")]
  WrongHeaderName,
  #[error("it holds a character that is not plain ASCII")]
  WrongHeaderValue,
  #[error("it holds only letters and digits")]
  WrongKey,
  #[error("it has {length} characters, and needs {expected}")]
  WrongLength { expected: usize, length: usize },
}

/// Checks a name against the others of its list, whatever the case of their letters. `id` is the item that gets the
/// name, or none for a new one, which also needs room in the list.
pub fn check_name<T: Named, U: Named>(value: &T, id: Option<ItemId>, items: &[Item<U>]) -> Result<(), CheckError> {
  let most = U::LIST.most();
  let count = items.len() + usize::from(id.is_none());
  if count > most {
    return Err(CheckError::new(
      Field::List,
      Problem::Full {
        most,
      },
    ));
  }
  let plain = |name: &str| name.trim().to_lowercase();
  let wanted = plain(value.name());
  if items
    .iter()
    .any(|item| Some(item.id) != id && plain(item.value.name()) == wanted)
  {
    return Err(CheckError::new(Field::Name, Problem::Taken));
  }
  Ok(())
}

/// Checks the length of a text and that it is one line.
pub fn line(field: Field, text: &str, most: usize) -> Result<(), CheckError> {
  let length = text.chars().count();
  let problem = if text.trim().is_empty() {
    Problem::Missing
  } else if text.chars().any(char::is_control) {
    Problem::ControlCharacter
  } else if length > most {
    Problem::TooLong {
      length,
      most,
    }
  } else {
    return Ok(());
  };
  Err(CheckError::new(field, problem))
}
