//! One palette for the plain transcript renderer.
//!
//! These values are SGR parameter strings, not escape sequences. Callers apply
//! them through [`display::paint`](crate::agent::display::paint), which enforces
//! the terminal capability checks: `NO_COLOR` and redirected stdout never
//! receive SGR. The Ledger keeps its own ratatui colours.
//!
//! The field names below are the plain renderer's roles. Values deliberately
//! preserve the colours already used by the plain frontend (including the
//! orange accent and dim risk text) so centralizing them is not a restyle.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlainTheme {
    /// Secondary text, metadata, context, and omitted-line markers.
    pub(crate) muted: &'static str,
    /// Emphasized text such as command words and headings.
    pub(crate) bold: &'static str,
    /// Primary brand accent (step headers and command prompts).
    pub(crate) accent: &'static str,
    /// Inline/code-like text and shell flags.
    pub(crate) code: &'static str,
    /// Successful/added text.
    pub(crate) green: &'static str,
    /// Failed/removed text.
    pub(crate) red: &'static str,
    /// Timeouts and warnings.
    pub(crate) warning: &'static str,
    /// Dim warning copy used by the risk line.
    pub(crate) risk: &'static str,

    // Named roles. Keeping aliases here means call sites name what they paint
    // rather than embedding SGR literals of their own.
    /// `$` prompt and the approval `>` marker.
    pub(crate) prompt: &'static str,
    /// Command words in shell highlighting.
    pub(crate) command: &'static str,
    /// Assistant reasoning and comments.
    pub(crate) thought: &'static str,
    /// Bold success text, including role labels and the finish status.
    pub(crate) green_bold: &'static str,
    /// Successful status text.
    pub(crate) success: &'static str,
    /// Failing status text.
    pub(crate) failure: &'static str,
    /// Timed-out status text.
    pub(crate) timeout: &'static str,
    /// Shell flag/option text.
    pub(crate) flag: &'static str,
    /// Quoted shell strings.
    pub(crate) string: &'static str,
    /// Shell variables.
    pub(crate) variable: &'static str,
    /// Shell operators (`|`, `&&`, `;`, redirections).
    pub(crate) operator: &'static str,
    /// Shell comments.
    pub(crate) comment: &'static str,
    /// Bold warning used by the legacy line-approval wording.
    pub(crate) approval_warning: &'static str,
    /// Blue help-key hint used by the legacy line-approval wording.
    pub(crate) approval_help: &'static str,
}

pub(crate) static THEME: PlainTheme = PlainTheme {
    muted: "2",
    bold: "1",
    accent: "1;38;5;208",
    code: "36",
    green: "32",
    red: "31",
    warning: "33",
    risk: "2;33",

    prompt: "1;38;5;208",
    command: "1",
    thought: "2",
    green_bold: "1;32",
    success: "1;32",
    failure: "31",
    timeout: "33",
    flag: "36",
    string: "32",
    variable: "35",
    operator: "1;33",
    comment: "2",
    approval_warning: "1;33",
    approval_help: "34",
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::display::{self, DisplayCaps};
    use insta::assert_snapshot;

    fn sample(caps: DisplayCaps) -> String {
        [
            ("muted", THEME.muted),
            ("bold", THEME.bold),
            ("accent", THEME.accent),
            ("code", THEME.code),
            ("green", THEME.green),
            ("red", THEME.red),
            ("warning", THEME.warning),
            ("risk", THEME.risk),
            ("prompt", THEME.prompt),
            ("command", THEME.command),
            ("thought", THEME.thought),
            ("green_bold", THEME.green_bold),
            ("success", THEME.success),
            ("failure", THEME.failure),
            ("timeout", THEME.timeout),
            ("flag", THEME.flag),
            ("string", THEME.string),
            ("variable", THEME.variable),
            ("operator", THEME.operator),
            ("comment", THEME.comment),
        ]
        .into_iter()
        .map(|(name, style)| format!("{name}: {}", display::paint(caps, style, name)))
        .collect::<Vec<_>>()
        .join("\n")
    }

    #[test]
    fn theme_sample_color_snapshot() {
        assert_snapshot!("theme_sample_ansi", sample(DisplayCaps::ansi()));
    }

    #[test]
    fn theme_sample_no_color_snapshot() {
        assert_snapshot!("theme_sample_no_color", sample(DisplayCaps::plain()));
    }

    #[test]
    fn no_color_and_piped_output_never_emit_sgr() {
        let caps = [
            DisplayCaps::resolve(true, true, true, Some("xterm")),
            DisplayCaps::resolve(false, true, false, Some("xterm")),
            DisplayCaps::plain(),
        ];
        for caps in caps {
            let rendered = sample(caps);
            assert!(
                !rendered.contains('\x1b'),
                "theme emitted SGR without colour: {rendered:?}"
            );
        }
    }
}
