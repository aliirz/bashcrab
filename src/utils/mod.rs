//! Shared utilities (logging helpers, Python-compatible RNG).

pub mod log;
pub mod py_random;

pub use log::add_file_handler;
pub use py_random::{python_shuffle, PythonRandom};
