use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod generate;
mod helpers;
mod projects;

pub use generate::*;
use helpers::*;
pub use projects::*;
