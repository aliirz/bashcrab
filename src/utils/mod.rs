//! Shared utilities (logging helpers, Python-compatible RNG).

pub mod log;
pub mod py_random;

pub use log::add_file_handler;
pub use py_random::{python_shuffle, PythonRandom};

/// Python repr for CLI diagnostics and lists of config paths.
pub fn python_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// CLI exception rendering; Ctrl+C escapes Python's Exception handler too.
pub fn report_cli_error(error: &anyhow::Error) -> i32 {
    if let Some(error) = error.downcast_ref::<crate::BashcrabError>() {
        let name = error.exception_name();
        if name == "KeyboardInterrupt" {
            return 130;
        }
        if name == "EOFError" {
            eprintln!("Aborted.");
            return 1;
        }
        match error {
            crate::BashcrabError::Uncaught { name, message } => eprintln!("{name}: {message}"),
            crate::BashcrabError::Config(message) => eprintln!("{name}: {message}"),
            _ => eprintln!("{name}: {error}"),
        }
    } else if error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::UnexpectedEof)
    {
        eprintln!("Aborted.");
    } else {
        eprintln!("RuntimeError: {error}");
    }
    1
}
