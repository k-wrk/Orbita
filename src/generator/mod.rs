use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod generate;
mod helpers;
mod kit;
mod locale;
mod model;
mod projects;

pub use generate::*;
use helpers::*;
pub use locale::*;
pub use model::*;
pub use projects::*;
