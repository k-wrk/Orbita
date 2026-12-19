use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod generate;
mod helpers;
mod icons;
mod kit;

/// The agent skills this `ob` carries, as (name, text).
pub fn agent_skills() -> &'static [(&'static str, &'static str)] {
    kit::AGENT_SKILLS
}
mod locale;
mod model;
mod projects;
mod register;
mod resource;
mod resource_apply;
mod resource_render;
mod resource_routes;
mod resource_rules;

pub use generate::*;
use helpers::*;
pub use icons::*;
pub use locale::*;
pub use model::*;
pub use projects::*;
pub use register::register_routes;
pub use resource::{
    Action, Field, Kind, Membership, Resource, Store, Via, load_resource, resource_names,
};
pub use resource_apply::{
    Applied, Plan, apply as apply_resource, generate_resource, migration_label,
    plan as plan_resource, targets as resource_targets,
};
