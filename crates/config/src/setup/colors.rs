//! Only the color names that the reader knows can leave this computer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Refusal;
use crate::{
  OwnTheme, Settings, Theme, Themes, check_name, recolor,
  theme::{BTOP_NAMES, OWN_NAMES},
};

type Colors = BTreeMap<String, u32>;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
  pub colors: BTreeMap<String, Colors>,
  pub dark: String,
  pub light: String,
}

impl Selection {
  pub fn new(settings: &Settings, folder: &Themes) -> Self {
    let mut colors = BTreeMap::new();
    let mut choose = |dark| {
      let name = settings.theme(dark);
      if let Some(own) = OwnTheme::named(name) {
        return own.name().to_owned();
      }
      if check_name(name, []).is_err() {
        return (if dark { OwnTheme::Dark } else { OwnTheme::Light }).name().to_owned();
      }
      if !colors.contains_key(name)
        && let Ok(theme) = folder.read(name)
        && theme.bad_lines().is_empty()
      {
        colors.insert(name.to_owned(), known(&theme));
      }
      name.to_owned()
    };
    let dark = choose(true);
    let light = choose(false);
    Self {
      colors,
      dark,
      light,
    }
  }

  pub fn check(&self) -> Result<(), Refusal> {
    let bad = || Refusal::Broken("themes".into());
    let chosen = [&self.dark, &self.light];
    for name in chosen {
      if OwnTheme::named(name).is_none() {
        check_name(name, []).map_err(|_| bad())?;
      }
    }
    if self.colors.len() > 2 {
      return Err(bad());
    }
    for (name, colors) in &self.colors {
      if !chosen.contains(&name)
        || OwnTheme::named(name).is_some()
        || colors.is_empty()
        || colors.values().any(|n| *n > 0xffffff)
        || named(colors).len() != colors.len()
      {
        return Err(bad());
      }
    }
    Ok(())
  }

  pub fn missing(&self) -> bool {
    [&self.dark, &self.light]
      .into_iter()
      .any(|name| OwnTheme::named(name).is_none() && !self.colors.contains_key(name))
  }

  pub fn same(&self, name: &str, theme: &Theme) -> bool {
    self.colors.get(name) == Some(&known(theme))
  }

  pub fn text(&self, name: &str) -> Result<Vec<u8>, Refusal> {
    let bad = || Refusal::Broken("themes".into());
    let colors = self.colors.get(name).ok_or_else(bad)?;
    recolor(&[], &named(colors)).map_err(|_| bad())
  }
}

fn known(theme: &Theme) -> Colors {
  BTOP_NAMES
    .into_iter()
    .chain(OWN_NAMES)
    .filter_map(|name| Some((name.to_owned(), theme.color(name)?)))
    .collect()
}

fn named(colors: &Colors) -> BTreeMap<&'static str, u32> {
  BTOP_NAMES
    .into_iter()
    .chain(OWN_NAMES)
    .filter_map(|name| Some((name, *colors.get(name)?)))
    .collect()
}
