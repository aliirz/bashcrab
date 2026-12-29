//! Bounded observations with environment-local full output for later paging.
use crate::{env::Environment, model::CommandOutput};
use serde_json::json;

/// True for a path to bashcrab's own saved output
/// (`/tmp/bashcrab-output-<id>/output.txt`, or its macOS `/private/tmp` form).
pub fn is_saved_output(path: &str) -> bool {
    let path = path.strip_prefix("/private").unwrap_or(path);
    path.strip_prefix("/tmp/bashcrab-output-")
        .and_then(|rest| rest.strip_suffix("/output.txt"))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

pub async fn persist(env: &dyn Environment, output: &mut CommandOutput) {
    if output.output.len() < 10_000 {
        return;
    }
    match env.save_output(&output.output).await {
        Ok(path) => {
            output.extra.insert("full_output_path".into(), json!(path));
        }
        Err(error) => {
            output
                .extra
                .insert("full_output_error".into(), json!(error.to_string()));
        }
    }
}

fn excerpt(text: &str) -> (String, String) {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut head = 0;
    let mut size = 0;
    while head < lines.len() && head < 120 && size + lines[head].len() <= 4000 {
        size += lines[head].len();
        head += 1;
    }
    let mut tail = lines.len();
    size = 0;
    while tail > head && lines.len() - tail < 120 && size + lines[tail - 1].len() <= 4000 {
        tail -= 1;
        size += lines[tail].len();
    }
    let ranges = match (head, lines.len() - tail) {
        (0, 0) => "none (individual lines exceed the preview budget)".into(),
        (0, _) => format!("{}-{}", tail + 1, lines.len()),
        (_, 0) => format!("1-{head}"),
        _ => format!("1-{head} and {}-{}", tail + 1, lines.len()),
    };
    (
        format!(
            "{}\n[output elided]\n{}",
            lines[..head].concat(),
            lines[tail..].concat()
        ),
        format!("{} lines; showing {ranges}", lines.len()),
    )
}

pub fn view(output: &CommandOutput) -> CommandOutput {
    let mut result = output.clone();
    if output.extra.contains_key("full_output_path") {
        result.output = excerpt(&output.output).0;
    }
    result
}

pub fn notice(output: &CommandOutput) -> Option<String> {
    if let Some(path) = output
        .extra
        .get("full_output_path")
        .and_then(|v| v.as_str())
    {
        Some(format!(
            "Full output: {path} ({}). Read more with: sed -n 'A,Bp' '{path}'",
            excerpt(&output.output).1
        ))
    } else {
        output
            .extra
            .get("full_output_error")
            .map(|_| "Full output could not be saved; no paging file is available.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_end_on_lines_and_single_long_line_is_bounded() {
        let text = (1..=1000)
            .map(|n| format!("{n:04} {}\n", "x".repeat(45)))
            .collect::<String>();
        let (shown, ranges) = excerpt(&text);
        assert!(shown.len() < 10_000);
        assert!(shown.starts_with("0001 "));
        assert!(shown.contains("1000 "));
        assert!(ranges.contains("1000 lines; showing 1-"));
        assert!(excerpt(&"x".repeat(50_000)).0.len() < 100);
    }
}
