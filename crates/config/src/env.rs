use std::path::PathBuf;

use typed_env::{Envar, EnvarDef};

pub static COMPOTE_IGNORE: &[&str] = &["CONFIG"];

pub static CONFIG_PATH: Envar<PathBuf> = Envar::on_demand("MAKO_CONFIG", || EnvarDef::Unset);
