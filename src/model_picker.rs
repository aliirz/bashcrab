//! Interactive model and connection picker.
//!
//! The OpenRouter catalog is public and is fetched without credentials. Only loopback
//! catalog URLs are accepted for offline tests; the real endpoint is always
//! HTTPS. Selected model names are written only after the key is available.

mod effort;
use effort::Effort;
pub use effort::{apply_saved_effort, saved_effort};

use crate::agent::display::{self, DisplayCaps};
use crate::providers::Provider;
use anyhow::{anyhow, bail, Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, Clear, ClearType};
use crossterm::{cursor, execute};
use std::io::{IsTerminal, Write};
use std::time::Duration;

const LIVE_CATALOG_URL: &str = "https://openrouter.ai/api/v1/models";
const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MODEL_ID_LEN: usize = 200;
const MAX_DISPLAY_LEN: usize = 120;
const MAX_VISIBLE_MODELS: usize = 7;

/// Keep display names separate from the wire ID and model capabilities.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CatalogModel {
    id: String,
    name: String,
    details: String,
    effort: Effort,
}

fn catalog_url() -> Result<String> {
    let Ok(raw) = std::env::var("BASHCRAB_OPENROUTER_CATALOG_URL") else {
        return Ok(LIVE_CATALOG_URL.to_string());
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(LIVE_CATALOG_URL.to_string());
    }
    let url = reqwest::Url::parse(raw)
        .with_context(|| format!("invalid BASHCRAB_OPENROUTER_CATALOG_URL `{raw}`"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("BASHCRAB_OPENROUTER_CATALOG_URL must use http or https");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("BASHCRAB_OPENROUTER_CATALOG_URL must not contain credentials");
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("BASHCRAB_OPENROUTER_CATALOG_URL has no host"))?;
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if !loopback {
        bail!("BASHCRAB_OPENROUTER_CATALOG_URL is restricted to loopback hosts");
    }
    Ok(url.into())
}

async fn fetch_catalog() -> Result<Vec<CatalogModel>> {
    let url = catalog_url()?;
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("bashcrab/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to build OpenRouter catalog client")?;
    // Deliberately unauthenticated: this is the public models catalog.
    let mut response = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("failed to fetch OpenRouter catalog from {url}"))?
        .error_for_status()
        .context("OpenRouter catalog request failed")?;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_CATALOG_BYTES as u64)
    {
        bail!("OpenRouter catalog response is too large");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.context("failed to read catalog")? {
        if body.len().saturating_add(chunk.len()) > MAX_CATALOG_BYTES {
            bail!("OpenRouter catalog response is too large");
        }
        body.extend_from_slice(&chunk);
    }
    parse_catalog(&body)
}

/// Parse the public `/api/v1/models` payload. Malformed individual entries are
/// skipped; they must never be shown or persisted.
fn parse_catalog(body: &[u8]) -> Result<Vec<CatalogModel>> {
    let value: serde_json::Value =
        serde_json::from_slice(body).context("invalid OpenRouter catalog JSON")?;
    let entries = value
        .get("data")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| anyhow!("OpenRouter catalog has no data array"))?;

    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(id) = object.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !valid_model_id(id) || !is_chat_model(object) {
            continue;
        }
        if !seen.insert(id.to_string()) {
            continue;
        }
        let name = object
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        // Some catalogs repeat the vendor, e.g. "DeepSeek: DeepSeek V4".
        let name = name
            .split_once(": ")
            .and_then(|(vendor, label)| {
                label
                    .strip_prefix(vendor)?
                    .starts_with(' ')
                    .then_some(label)
            })
            .unwrap_or(name);
        let mut details = Vec::new();
        if let Some(ctx) = entry["context_length"].as_u64().filter(|n| *n > 0) {
            details.push(format!("{}k ctx", ctx.div_ceil(1000)));
        }
        if entry["architecture"]["input_modalities"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "image"))
        {
            details.push("vision".into());
        }
        models.push(CatalogModel {
            id: id.to_string(),
            name: sanitize_display(name),
            effort: Effort::parse(Provider::Openrouter, entry),
            details: details.join(" · "),
        });
    }
    // Keep the catalog order within each group, including free models.
    models.sort_by_key(|m| m.id.ends_with(":batch") || m.id.ends_with(":tee"));
    Ok(models)
}

pub(crate) fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_MODEL_ID_LEN
        && id == id.trim()
        && !id.starts_with('/')
        && !id.ends_with('/')
        && !id.contains("//")
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | ':' | '/' | '@' | '+')
        })
}

fn is_chat_model(entry: &serde_json::Map<String, serde_json::Value>) -> bool {
    let Some(architecture) = entry
        .get("architecture")
        .and_then(serde_json::Value::as_object)
    else {
        return true;
    };
    if let Some(outputs) = architecture
        .get("output_modalities")
        .and_then(serde_json::Value::as_array)
    {
        let outputs: Vec<&str> = outputs
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        if !outputs.is_empty() {
            return outputs.iter().any(|m| m.eq_ignore_ascii_case("text"));
        }
    }
    if let Some(modality) = architecture
        .get("modality")
        .and_then(serde_json::Value::as_str)
    {
        if let Some((_, output)) = modality.split_once("->") {
            return output
                .split('+')
                .any(|m| m.trim().eq_ignore_ascii_case("text"));
        }
    }
    true
}

/// Canonical mini/LiteLLM name for an upstream OpenRouter model id.
///
/// The first `openrouter/` selects the transport and is stripped on the wire.
/// An upstream ID such as `openrouter/auto` must therefore keep *both* prefixes here.
fn canonical_model_name(upstream_id: &str) -> Result<String> {
    if !valid_model_id(upstream_id) {
        bail!("invalid OpenRouter model id");
    }
    Ok(format!("openrouter/{upstream_id}"))
}

fn is_bidi_or_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Remove terminal escapes/control characters from untrusted catalog text.
fn sanitize_display(input: &str) -> String {
    let mut cleaned = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    // CSI: ESC [ parameters... final byte @..~
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: ESC ] ... BEL or ESC \
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            cleaned.push(' ');
            continue;
        }
        if c.is_control() || is_bidi_or_invisible(c) {
            if c.is_whitespace() {
                cleaned.push(' ');
            }
            continue;
        }
        cleaned.push(c);
    }
    let mut text = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX_DISPLAY_LEN {
        text = text.chars().take(MAX_DISPLAY_LEN - 1).collect();
        text.push('…');
    }
    text
}

fn matches_query(model: &CatalogModel, query: &str) -> bool {
    let id = model.id.to_lowercase();
    let name = model.name.to_lowercase();
    let details = model.details.to_lowercase();
    query.split_whitespace().all(|token| {
        let q = token.to_lowercase();
        let fuzzy = |value: &str| {
            let mut chars = value.chars();
            q.chars().all(|needle| chars.any(|c| c == needle))
        };
        id.contains(&q)
            || name.contains(&q)
            || details.contains(&q)
            || (q == "reasoning" && !model.effort.levels.is_empty())
            || (q.len() >= 3 && (fuzzy(&id) || fuzzy(&name)))
    })
}

fn filtered_indices(models: &[CatalogModel], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..models.len()).collect();
    }
    models
        .iter()
        .enumerate()
        .filter(|(_, model)| matches_query(model, query))
        .map(|(index, _)| index)
        .collect()
}

struct PickerState {
    provider: Option<Provider>,
    query: String,
    selected: usize,
    efforts: std::collections::HashMap<usize, &'static str>,
}

impl PickerState {
    fn new() -> Self {
        Self {
            provider: Some(Provider::Openrouter),
            query: String::new(),
            selected: 0,
            efforts: Default::default(),
        }
    }

    fn clamp_selection(&mut self, models: &[CatalogModel]) {
        let count = filtered_indices(models, &self.query).len();
        if count == 0 {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(count - 1);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerAction {
    Continue,
    Accept,
    Cancel,
}

fn handle_picker_key(
    state: &mut PickerState,
    models: &[CatalogModel],
    key: KeyEvent,
) -> PickerAction {
    if key.kind == KeyEventKind::Release {
        return PickerAction::Continue;
    }
    let modifiers = key.modifiers;
    if modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c' | 'q') => PickerAction::Cancel,
            KeyCode::Char('u') => {
                state.query.clear();
                state.selected = 0;
                PickerAction::Continue
            }
            // Never let a control shortcut leak into the search query.
            _ => PickerAction::Continue,
        };
    }
    if modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) {
        return PickerAction::Continue;
    }
    let matches = filtered_indices(models, &state.query);
    match key.code {
        KeyCode::Esc => PickerAction::Cancel,
        KeyCode::Left | KeyCode::Right => {
            if let Some(&index) = matches.get(state.selected) {
                let current = state.efforts.get(&index).copied();
                match models[index]
                    .effort
                    .cycle(current, key.code == KeyCode::Right)
                {
                    Some(level) => {
                        state.efforts.insert(index, level);
                    }
                    None => {
                        state.efforts.remove(&index);
                    }
                }
            }
            PickerAction::Continue
        }
        KeyCode::Up => {
            if !matches.is_empty() {
                state.selected = if state.selected == 0 {
                    matches.len() - 1
                } else {
                    state.selected - 1
                };
            }
            PickerAction::Continue
        }
        KeyCode::Down => {
            if !matches.is_empty() {
                state.selected = (state.selected + 1) % matches.len();
            }
            PickerAction::Continue
        }
        KeyCode::PageUp => {
            state.selected = state.selected.saturating_sub(MAX_VISIBLE_MODELS);
            PickerAction::Continue
        }
        KeyCode::PageDown => {
            if !matches.is_empty() {
                state.selected =
                    (state.selected + MAX_VISIBLE_MODELS).min(matches.len().saturating_sub(1));
            }
            PickerAction::Continue
        }
        KeyCode::Enter => {
            if matches.is_empty() {
                PickerAction::Continue
            } else {
                PickerAction::Accept
            }
        }
        KeyCode::Backspace => {
            state.query.pop();
            state.selected = 0;
            PickerAction::Continue
        }
        KeyCode::Char(c) if !c.is_control() => {
            state.query.push(c);
            state.selected = 0;
            PickerAction::Continue
        }
        _ => PickerAction::Continue,
    }
}

struct PickerTerminal {
    raw: bool,
    rows: u16,
}

impl PickerTerminal {
    fn enter() -> std::io::Result<Self> {
        let raw = !terminal::is_raw_mode_enabled()?;
        terminal::enable_raw_mode()?;
        let guard = Self { raw, rows: 0 };
        execute!(std::io::stdout(), cursor::Hide)?;
        Ok(guard)
    }

    fn clear(&mut self) -> std::io::Result<()> {
        if self.rows > 0 {
            execute!(
                std::io::stdout(),
                cursor::MoveUp(self.rows),
                cursor::MoveToColumn(0),
                Clear(ClearType::FromCursorDown)
            )?;
            self.rows = 0;
        }
        Ok(())
    }

    fn restore(&mut self) -> std::io::Result<()> {
        let mut first_error = None;
        if let Err(error) = self
            .clear()
            .and_then(|_| execute!(std::io::stdout(), cursor::Show))
        {
            first_error = Some(error);
        }
        if self.raw {
            if let Err(error) = terminal::disable_raw_mode() {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            self.raw = false;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for PickerTerminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn draw_picker(
    output: &mut impl Write,
    state: &PickerState,
    models: &[CatalogModel],
) -> std::io::Result<u16> {
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    draw_picker_sized(
        output,
        state,
        models,
        if cols == 0 { 80 } else { cols },
        if rows == 0 { 24 } else { rows },
    )
}

fn draw_picker_sized(
    output: &mut impl Write,
    state: &PickerState,
    models: &[CatalogModel],
    width: u16,
    height: u16,
) -> std::io::Result<u16> {
    let matches = filtered_indices(models, &state.query);
    let selected = matches.get(state.selected).copied();
    let adjustable = selected.is_some_and(|i| !models[i].effort.levels.is_empty());
    let show_details = state.provider.is_some() && height >= 6;
    let reserved = 3 + usize::from(show_details) + usize::from(adjustable);
    let visible = MAX_VISIBLE_MODELS
        .min((height as usize).saturating_sub(reserved).max(1))
        .min(matches.len());
    let start = state
        .selected
        .saturating_sub(visible / 2)
        .min(matches.len() - visible);
    let mut row = 0;
    let caps = DisplayCaps::detect();
    let mut put = |mut text: String,
                   style: fn(DisplayCaps, &str) -> String|
     -> std::io::Result<()> {
        if row >= height {
            return Ok(());
        }
        while ratatui::text::Line::from(text.as_str()).width() > width.saturating_sub(1) as usize {
            text.pop();
        }
        write!(output, "{}\r\n", style(caps, &text))?;
        row += 1;
        Ok(())
    };
    let title = match state.provider {
        Some(Provider::Chatgpt) => "Select a ChatGPT model",
        Some(Provider::Openrouter) => "Select an OpenRouter model",
        Some(Provider::Openai) => "OpenAI API · separate billing",
        None => "Select a provider",
    };
    let count = if matches.len() > visible {
        format!("  {}/{}", state.selected + 1, matches.len())
    } else {
        String::new()
    };
    put(format!("{title}{count}"), |caps, title| {
        display::paint(caps, "1", title)
    })?;
    put(
        format!("Search: {}", sanitize_display(&state.query)),
        display::secondary,
    )?;
    if let Some(index) = selected {
        for &i in matches.iter().skip(start).take(visible) {
            let model = &models[i];
            let marker = if i == index { ">" } else { " " };
            let label = if model.name.is_empty() {
                &model.id
            } else {
                &model.name
            };
            put(
                format!("{marker} {}", sanitize_display(label)),
                if i == index {
                    display::accent
                } else {
                    |_, text| text.to_owned()
                },
            )?;
        }
        let m = &models[index];
        if adjustable {
            let current = state.efforts.get(&index).copied();
            let label = match (current, m.effort.default) {
                (Some(value), _) => value.to_string(),
                (_, Some(default)) => format!("auto ({default})"),
                _ => "auto".into(),
            };
            put(format!("  Effort  ← {label} →"), display::accent)?;
        }
        if show_details {
            let mut detail = Vec::new();
            if m.name != m.id && !m.name.is_empty() {
                detail.push(m.id.as_str());
            }
            if !m.details.is_empty() {
                detail.push(m.details.as_str());
            }
            if !detail.is_empty() {
                put(format!("  {}", detail.join(" · ")), display::secondary)?;
            }
        }
    } else {
        put("  No matching models".into(), display::secondary)?;
    }
    put(
        if state.provider.is_some() && width < 46 {
            "Tab: providers  Enter  Esc"
        } else if state.provider.is_some() {
            "Tab: providers   Enter: select   Esc: cancel"
        } else {
            "Enter: select   Esc: cancel"
        }
        .into(),
        display::secondary,
    )?;
    output.flush()?;
    Ok(row)
}

enum Choice {
    Model(CatalogModel, Option<&'static str>),
    Switch,
    Cancel,
}
fn run_picker(
    models: &[CatalogModel],
    provider: Option<Provider>,
    active: Option<&str>,
) -> Result<Choice> {
    let mut terminal = PickerTerminal::enter().context("failed to initialize terminal")?;
    let mut output = std::io::stdout();
    let mut state = PickerState::new();
    state.provider = provider;
    if let Some(p) = provider {
        let saved = effort::read()?;
        for (index, m) in models.iter().enumerate() {
            let canonical = format!("{}/{}", p.prefix(), m.id);
            if active == Some(&canonical) {
                state.selected = index;
            }
            if let Some(value) = saved.get(&canonical) {
                if let Some(&level) = m.effort.levels.iter().find(|&&v| v == value) {
                    state.efforts.insert(index, level);
                }
            }
        }
    }
    let selected = loop {
        terminal.clear()?;
        terminal.rows =
            draw_picker(&mut output, &state, models).context("failed to draw model picker")?;
        let Event::Key(key) = event::read().context("failed to read terminal input")? else {
            continue;
        };
        if provider.is_some() && key.code == KeyCode::Tab && key.kind != KeyEventKind::Release {
            break Choice::Switch;
        }
        state.clamp_selection(models);
        match handle_picker_key(&mut state, models, key) {
            PickerAction::Continue => {
                state.clamp_selection(models);
            }
            PickerAction::Cancel => break Choice::Cancel,
            PickerAction::Accept => {
                let matches = filtered_indices(models, &state.query);
                break matches
                    .get(state.selected)
                    .map(|index| {
                        Choice::Model(models[*index].clone(), state.efforts.get(index).copied())
                    })
                    .unwrap_or(Choice::Cancel);
            }
        }
    };
    terminal.restore().context("failed to restore terminal")?;
    Ok(selected)
}

fn chatgpt_models(body: &serde_json::Value) -> Result<Vec<CatalogModel>> {
    let entries = body["models"]
        .as_array()
        .context("Invalid ChatGPT catalog")?;
    let models: Vec<_> = entries
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let id = m["slug"].as_str()?;
            if !valid_model_id(id) || id.contains('/') {
                return None;
            }
            Some(CatalogModel {
                id: id.to_owned(),
                name: sanitize_display(m["display_name"].as_str().unwrap_or(id)),
                effort: Effort::parse(Provider::Chatgpt, m),
                ..Default::default()
            })
        })
        .collect();
    if models.is_empty() {
        bail!("No visible models for this ChatGPT workspace")
    }
    Ok(models)
}

fn api_models(body: &serde_json::Value) -> Result<Vec<CatalogModel>> {
    let mut models: Vec<_> = body["data"]
        .as_array()
        .context("Invalid OpenAI API catalog")?
        .iter()
        .filter_map(|entry| entry["id"].as_str().map(|id| (id, entry)))
        .filter(|(id, _)| {
            valid_model_id(id)
                && !id.contains('/')
                && (id.starts_with("gpt-")
                    || id == &"o1"
                    || id.starts_with("o1-20")
                    || id.starts_with("o3")
                    || id.starts_with("o4"))
                && ![
                    "realtime",
                    "audio",
                    "transcribe",
                    "image",
                    "tts",
                    "search",
                    "codex",
                    "deep-research",
                ]
                .iter()
                .any(|s| id.contains(s))
        })
        .map(|(id, entry)| CatalogModel {
            id: id.to_owned(),
            effort: Effort::parse(Provider::Openai, entry),
            ..Default::default()
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

async fn catalog(provider: Provider) -> Result<Vec<CatalogModel>> {
    let http = crate::chatgpt::client()?;
    let token = match provider {
        Provider::Openrouter => return fetch_catalog().await,
        Provider::Chatgpt => crate::chatgpt::token(&http).await?,
        Provider::Openai => {
            provider.ensure_key()?;
            std::env::var("OPENAI_API_KEY")?
        }
    };
    let response = http
        .get("https://api.openai.com/v1/models")
        .bearer_auth(token)
        .send()
        .await?;
    if !response.status().is_success() {
        bail!(
            "{} catalog unavailable ({}). Check access with bashcrab auth status.",
            provider.label(),
            response.status()
        )
    }
    let body = response.json().await?;
    if provider == Provider::Chatgpt {
        chatgpt_models(&body)
    } else {
        api_models(&body)
    }
}

pub fn choose_provider() -> Result<Option<Provider>> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("Specify a provider: openrouter, chatgpt or openai")
    }
    let mut rows = Vec::new();
    for p in Provider::ALL {
        let status = p.status().unwrap_or("unavailable");
        rows.push(CatalogModel {
            id: p.prefix().into(),
            name: format!("{} · {status}", p.label()),
            ..Default::default()
        });
    }
    match run_picker(&rows, None, None)? {
        Choice::Model(m, _) => Ok(Provider::ALL.into_iter().find(|p| p.prefix() == m.id)),
        _ => Ok(None),
    }
}

pub async fn pick_and_save() -> Result<Option<String>> {
    let active = std::env::var("MSWEA_MODEL_NAME").ok();
    pick_for(active.as_deref()).await
}

pub async fn pick_for(active: Option<&str>) -> Result<Option<String>> {
    let provider = active
        .and_then(Provider::from_model)
        .unwrap_or(Provider::Openrouter);
    pick(provider, active).await
}

pub async fn pick_provider(provider: Provider) -> Result<Option<String>> {
    let active = std::env::var("MSWEA_MODEL_NAME").ok();
    pick(provider, active.as_deref()).await
}

async fn pick(mut provider: Provider, active: Option<&str>) -> Result<Option<String>> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Ok(None);
    }
    let (canonical, level) = loop {
        eprintln!("Fetching {} models…", provider.label());
        let models = match catalog(provider).await {
            Ok(models) if !models.is_empty() => models,
            result => {
                if let Err(e) = result {
                    eprintln!("{e}")
                } else {
                    eprintln!("No usable models available.")
                }
                vec![]
            }
        };
        let choice = if models.is_empty() {
            Choice::Switch
        } else {
            run_picker(&models, Some(provider), active)?
        };
        match choice {
            Choice::Cancel => return Ok(None),
            Choice::Switch => {
                let Some(next) = choose_provider()? else {
                    return Ok(None);
                };
                provider = next;
                if provider == Provider::Chatgpt && !crate::chatgpt::connected().await? {
                    provider.login().await?;
                }
            }
            Choice::Model(m, level) if provider == Provider::Openrouter => {
                ensure_openrouter_key()?;
                break (canonical_model_name(&m.id)?, level);
            }
            Choice::Model(m, level) => break (format!("{}/{}", provider.prefix(), m.id), level),
        }
    };
    effort::save(&canonical, level)?;
    crate::global_config::set_key("MSWEA_MODEL_NAME", &canonical)
        .context("failed to save selected model")?;
    // Keep the already-running process consistent with the just-written file.
    std::env::set_var("MSWEA_MODEL_NAME", &canonical);
    Ok(Some(canonical))
}

pub fn ensure_openrouter_key() -> Result<()> {
    Provider::Openrouter.ensure_key()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn account_catalogs_keep_billing_routes_separate() {
        let body = serde_json::json!({
            "models":[{"visibility":"list","slug":"gpt-visible","display_name":"Example"},{"visibility":"hide","slug":"hidden"},{"visibility":"list","slug":"invalid/id"}],
            "data":[{"id":"gpt-4o"},{"id":"gpt-image-1"},{"id":"gpt-4o-transcribe"},{"id":"text-embedding-3-small"}]
        });
        let plan = chatgpt_models(&body).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].id, "gpt-visible");
        let api = api_models(&body).unwrap();
        assert_eq!(api.len(), 1);
        assert_eq!(api[0].id, "gpt-4o");
        assert_eq!(
            Provider::from_model("openrouter/openai/gpt-4o"),
            Some(Provider::Openrouter)
        );
        assert_eq!(
            Provider::from_model("openai/gpt-4o"),
            Some(Provider::Openai)
        );
        assert_eq!(
            Provider::from_model("chatgpt/gpt-4o"),
            Some(Provider::Chatgpt)
        );
    }

    #[test]
    fn parses_catalog_and_filters_non_chat_entries() {
        let body = br#"{
            "data": [
                {"id":"openai/gpt-4o","name":"GPT-4o","architecture":{"output_modalities":["text"]}},
                {"id":"openrouter/auto","name":"Auto Router","architecture":{"modality":"text->text"}},
                {"id":"vendor/embed","name":"Embedding","architecture":{"output_modalities":["embeddings"]}},
                {"id":"vendor/image","name":"Image","architecture":{"modality":"text->image"}},
                {"id":"openai/gpt-4o","name":"duplicate"},
                {"id":"bad\nid","name":"injected"}
            ]
        }"#;
        let models = parse_catalog(body).unwrap();
        assert_eq!(
            models,
            vec![
                CatalogModel {
                    id: "openai/gpt-4o".into(),
                    name: "GPT-4o".into(),
                    ..Default::default()
                },
                CatalogModel {
                    id: "openrouter/auto".into(),
                    name: "Auto Router".into(),
                    ..Default::default()
                }
            ]
        );
    }

    #[test]
    fn standard_models_precede_searchable_variants() {
        let models = parse_catalog(
            br#"{"data":[
            {"id":"demo/v4:batch","name":"Demo: Demo V4 (batch)"},
            {"id":"demo/v4:tee","name":"Demo: Demo V4 (TEE)"},
            {"id":"demo/v4","name":"Demo: Demo V4"},
            {"id":"vendor/one","name":"Vendor: One"}
        ]}"#,
        )
        .unwrap();
        assert_eq!(models[0].name, "Demo V4");
        assert_eq!(models[1].name, "Vendor: One");
        assert_eq!(filtered_indices(&models, "batch"), [2]);
        assert_eq!(filtered_indices(&models, "tee"), [3]);
    }

    #[test]
    fn picker_rows_fit_the_viewport_and_include_the_highlighted_id() {
        let models: Vec<_> = (0..30)
            .map(|n| CatalogModel {
                id: format!("demo/{n}"),
                name: "long ".repeat(20),
                ..Default::default()
            })
            .collect();
        let state = PickerState {
            provider: Some(Provider::Openrouter),
            query: String::new(),
            selected: 22,
            efforts: Default::default(),
        };
        let mut buf = Vec::new();
        draw_picker_sized(&mut buf, &state, &models, 32, 8).unwrap();
        let screen = String::from_utf8(buf).unwrap();
        assert!(screen.contains("> long"));
        assert!(!screen.contains("Effort"));
        assert!(screen.contains("  demo/22"));
        assert!(!screen.contains("demo/0"));
        assert!(screen.lines().count() <= 8);
        assert!(screen
            .lines()
            .all(|line| ratatui::text::Line::from(line).width() < 32));
        assert!(!screen.contains("\x1b[2J"));
        assert!(!screen.contains("\x1b[?1049h"));
    }

    #[test]
    fn malformed_catalog_is_an_error() {
        assert!(parse_catalog(b"not json").is_err());
        assert!(parse_catalog(b"{}").is_err());
    }

    #[test]
    fn canonical_name_preserves_auto_prefix_and_rejects_unsafe_ids() {
        assert_eq!(
            canonical_model_name("openai/gpt-4o").unwrap(),
            "openrouter/openai/gpt-4o"
        );
        assert_eq!(
            canonical_model_name("openrouter/auto").unwrap(),
            "openrouter/openrouter/auto"
        );
        assert!(canonical_model_name("evil'\nKEY=value").is_err());
        assert!(canonical_model_name("").is_err());
    }

    #[test]
    fn display_sanitizes_ansi_controls_and_bidi() {
        let text = sanitize_display("safe\u{1b}[31mred\u{1b}[0m\nnext\u{202e}");
        assert_eq!(text, "safe red next");
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\n'));
    }

    #[test]
    fn search_matches_id_and_name_and_controls_do_not_leak() {
        let models = vec![
            CatalogModel {
                id: "openai/gpt-4o".into(),
                name: "GPT-4o".into(),
                ..Default::default()
            },
            CatalogModel {
                id: "anthropic/claude".into(),
                name: "Claude".into(),
                ..Default::default()
            },
        ];
        let mut state = PickerState::new();
        for c in "claude".chars() {
            assert_eq!(
                handle_picker_key(
                    &mut state,
                    &models,
                    key(KeyCode::Char(c), KeyModifiers::NONE)
                ),
                PickerAction::Continue
            );
        }
        assert_eq!(filtered_indices(&models, &state.query), vec![1]);
        assert_eq!(
            handle_picker_key(
                &mut state,
                &models,
                key(KeyCode::Char('c'), KeyModifiers::CONTROL)
            ),
            PickerAction::Cancel
        );
        assert_eq!(state.query, "claude");
        assert_eq!(
            handle_picker_key(
                &mut state,
                &models,
                key(KeyCode::Char('u'), KeyModifiers::CONTROL)
            ),
            PickerAction::Continue
        );
        assert!(state.query.is_empty());
        assert_eq!(
            handle_picker_key(
                &mut state,
                &models,
                key(KeyCode::Char('a'), KeyModifiers::ALT)
            ),
            PickerAction::Continue
        );
        assert!(state.query.is_empty());
    }

    #[test]
    fn search_can_type_j_and_k_in_model_names() {
        let mut state = PickerState::new();
        for c in "jackfruit deepseek".chars() {
            handle_picker_key(&mut state, &[], key(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(state.query, "jackfruit deepseek");
    }

    #[test]
    fn arrows_wrap_and_escape_cancels() {
        let models = vec![
            CatalogModel {
                id: "a/one".into(),
                name: "One".into(),
                ..Default::default()
            },
            CatalogModel {
                id: "b/two".into(),
                name: "Two".into(),
                ..Default::default()
            },
        ];
        let mut state = PickerState::new();
        assert_eq!(
            handle_picker_key(&mut state, &models, key(KeyCode::Down, KeyModifiers::NONE)),
            PickerAction::Continue
        );
        assert_eq!(state.selected, 1);
        assert_eq!(
            handle_picker_key(&mut state, &models, key(KeyCode::Down, KeyModifiers::NONE)),
            PickerAction::Continue
        );
        assert_eq!(state.selected, 0);
        assert_eq!(
            handle_picker_key(&mut state, &models, key(KeyCode::Esc, KeyModifiers::NONE)),
            PickerAction::Cancel
        );
    }

    #[test]
    fn non_loopback_catalog_url_is_rejected() {
        let old = std::env::var_os("BASHCRAB_OPENROUTER_CATALOG_URL");
        std::env::set_var(
            "BASHCRAB_OPENROUTER_CATALOG_URL",
            "http://example.com/models",
        );
        assert!(catalog_url().is_err());
        std::env::set_var(
            "BASHCRAB_OPENROUTER_CATALOG_URL",
            "http://127.0.0.1:1234/models",
        );
        assert_eq!(catalog_url().unwrap(), "http://127.0.0.1:1234/models");
        match old {
            Some(value) => std::env::set_var("BASHCRAB_OPENROUTER_CATALOG_URL", value),
            None => std::env::remove_var("BASHCRAB_OPENROUTER_CATALOG_URL"),
        }
    }

    #[tokio::test]
    async fn picker_is_a_noop_without_a_tty() {
        if std::io::stdin().is_terminal() {
            return;
        }
        let result = pick_and_save().await.unwrap();
        assert_eq!(result, None);
    }
}
