//! The names that the watcher takes for the items of one list.

use std::collections::HashSet;

use mako_model::NAME;

/// Why an item cannot have a name on the watcher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameProblem {
  Missing,
  /// Another item there has it, whatever the case of the letters.
  Taken,
  TooLong {
    length: usize,
  },
  /// Another of the wanted names is the same.
  Twice,
}

/// Finds what is wrong with names that items would get on the watcher. `taken` has the names of the other items there.
pub fn check_names(wanted: &[String], taken: &[&str]) -> Vec<Option<NameProblem>> {
  let taken: HashSet<_> = taken.iter().copied().map(plain).collect();
  let mut chosen = HashSet::new();
  let check = |name: &String| {
    let (length, name) = (name.trim().chars().count(), plain(name));
    if name.is_empty() {
      Some(NameProblem::Missing)
    } else if length > NAME {
      Some(NameProblem::TooLong {
        length,
      })
    } else if taken.contains(&name) {
      Some(NameProblem::Taken)
    } else {
      (!chosen.insert(name)).then_some(NameProblem::Twice)
    }
  };
  wanted.iter().map(check).collect()
}

/// Gives each item a name that the watcher takes, which is its own where that works.
pub fn propose_names(wanted: &[String], taken: &[&str]) -> Vec<String> {
  let mut gone: HashSet<_> = taken.iter().copied().map(plain).collect();
  let propose = |name: &String| {
    let cut = |most: usize| name.trim().chars().take(most).collect::<String>().trim_end().to_owned();
    let mut proposal = cut(NAME);
    let mut number = 2;
    while !gone.insert(plain(&proposal)) {
      let end = format!(" {number}");
      proposal = cut(NAME - end.len()) + &end;
      number += 1;
    }
    proposal
  };
  wanted.iter().map(propose).collect()
}

/// The form in which the watcher compares names.
fn plain(name: &str) -> String {
  name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
  }

  mod check_names {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_finds_what_the_watcher_would_refuse() {
      let long = "é".repeat(101);
      let wanted = names(&["pi", " STUDIO ", "nas", "NAS", " ", &long, &long[2..]]);
      let expected = [
        None,
        Some(NameProblem::Taken),
        None,
        Some(NameProblem::Twice),
        Some(NameProblem::Missing),
        Some(NameProblem::TooLong {
          length: 101,
        }),
        None,
      ];
      assert_eq!(check_names(&wanted, &["Studio"]), expected);
    }
  }

  mod propose_names {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_names_that_the_watcher_takes() {
      let long = "é".repeat(120);
      let wanted = names(&["pi", "STUDIO", "nas", "NAS", "Nas", &long, &long]);
      let proposed = propose_names(&wanted, &["Studio", "studio 2"]);
      let cut = "é".repeat(98) + " 2";
      let expected = ["pi", "STUDIO 3", "nas", "NAS 2", "Nas 3", &"é".repeat(100), &cut];
      assert_eq!(proposed, expected);
      let problems = check_names(&proposed, &["Studio", "studio 2"]);
      assert!(problems.iter().all(Option::is_none), "{problems:?}");
    }
  }
}
