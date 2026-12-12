//! Shared minijinja setup matching mini StrictUndefined (G35).

use minijinja::{Environment, UndefinedBehavior};

/// Create a Jinja environment with StrictUndefined semantics.
pub fn strict_env() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env
}
