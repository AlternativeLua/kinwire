//! How an agent is started with one of its accounts, or with a model on this computer.

use crate::claude;
use crate::home::Home;
use crate::node::Opening;
use crate::providers::{self, Kind, Login, Provider};
use anyhow::{Context, Result, anyhow, bail};
use std::process::Command;

/// How many tokens Ollama recommends for agents that write code.
pub const ENOUGH: u64 = 64_000;

/// Which model is meant, where the login does not say it and there is only one.
pub fn model_of(login: &Login, start: &str) -> Result<String> {
    let provider = login.provider;
    let models = provider.models().map_err(|error| anyhow!("{error:#}. Start it, for example with: {start}"))?;
    Ok(match (login.account.as_str(), &models[..]) {
        (_, []) => bail!("{} has no models yet; get one there first", provider.name),
        ("", [only]) => only.clone(),
        ("", _) => bail!("say which model: kinwire open --with {}/{}\nThere are: {}", provider.id, models[0], models.join(", ")),
        // Ollama also takes a name without its tag, which is then the latest.
        (name, _) if models.iter().any(|m| m == name || m.strip_suffix(":latest") == Some(name)) => name.to_string(),
        (name, _) => bail!("{} has no model {name}. There are: {}", provider.name, models.join(", ")),
    })
}

pub fn too_small(size: u64) -> String {
    format!(
        "Ollama gives this model {size} tokens, and Claude Code needs {ENOUGH} or more. What does not fit is forgotten without a \
         word. Set a larger context length in Ollama’s settings, or start it with: OLLAMA_CONTEXT_LENGTH={ENOUGH} ollama serve"
    )
}

/// Has Claude Code ask a model on this computer, and nobody else.
pub fn use_local(provider: &'static Provider, model: &str, size: Option<u64>, claude: &mut Command) -> Result<()> {
    let address = provider.address().context("it has no address")?;
    // Claude Code cannot know this about a model that is not from Anthropic, and takes it for far more.
    if let Some(size) = size {
        claude.env("CLAUDE_CODE_MAX_CONTEXT_TOKENS", size.to_string());
    }
    // Whatever would lead to Anthropic or another service is taken out, so that nothing goes there by accident.
    let others = [
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ];
    for key in others {
        claude.env_remove(key);
    }
    let token = std::env::var("LLAMA_API_KEY").ok().filter(|_| provider.id == "llamacpp").unwrap_or_else(|| provider.id.into());
    claude
        .env("ANTHROPIC_BASE_URL", address)
        .env("ANTHROPIC_AUTH_TOKEN", token)
        .env("CLAUDE_CODE_ATTRIBUTION_HEADER", "0")
        .env(providers::LOGIN, Login { provider, account: model.into() }.key());
    // Small tasks and helpers ask for models by these names, which only Anthropic has.
    for size in ["OPUS", "SONNET", "HAIKU"] {
        claude.env(format!("ANTHROPIC_DEFAULT_{size}_MODEL"), model);
    }
    Ok(())
}

/// The program of a login, ready to be started, without asking anyone anything. What the person should know comes with it.
pub fn quietly(home: &Home, login: &Login) -> Result<(Command, Option<String>)> {
    let provider = login.provider;
    let path = provider.path().with_context(|| provider.missing())?;
    let mut agent = Command::new(path);
    let mut note = None;
    match &provider.kind {
        Kind::Claude if login.account.is_empty() => {}
        Kind::Claude => {
            let folder = login.folder()?;
            // Whoever shows the limits of the plan does so for every account.
            if claude::limits(&claude::settings_file()?).unwrap_or(false) {
                claude::set_limits(&folder.join("settings.json"), &home.status_line(&login.account), true)?;
            }
            if !claude::has_plugin(&folder) {
                note = Some("This account does not have the plugin of Kinwire, so others cannot reach this session".into());
            }
            agent.env("CLAUDE_CONFIG_DIR", folder);
        }
        Kind::Local { start, .. } => {
            let model = model_of(login, start)?;
            let size = provider.context(&model);
            note = size.filter(|size| *size < ENOUGH).map(too_small);
            use_local(provider, &model, size, &mut agent)?;
            agent.args(["--model", &model]);
        }
        Kind::Folder { var, .. } => {
            if !crate::connect::is_there(login) {
                note = Some("Kinwire is not part of this agent yet. Add it in the settings, under Agents".into());
            }
            if !login.account.is_empty() {
                agent.env(var, login.folder()?);
            }
        }
        Kind::Single => {
            let added = crate::connect::is_there(login);
            let first =
                "Antigravity cannot ask you here. What its own settings do not allow is refused, so allow it there first.";
            let second = if added { "" } else { " Kinwire is not part of it yet. Add it in the settings, under Agents." };
            note = Some(format!("{first}{second}"));
        }
    }
    crate::keys::hand_over(login, &mut agent)?;
    Ok((agent, note))
}

fn capital(text: &str) -> String {
    let mut rest = text.chars();
    rest.next().map(|c| c.to_uppercase().chain(rest).collect()).unwrap_or_default()
}

pub fn switched(open: &Opening, why: &str) -> String {
    let preferred = capital(&providers::said(&open.preferred));
    let used = providers::said(&open.login);
    match why {
        "hit" => format!("{preferred} is at its limit, so this session uses {used}."),
        "near" => format!("{preferred} is near its limit, so this session uses {used}."),
        "missing" => format!("The folder of {preferred} is missing, so this session uses {used}."),
        amount => format!("{preferred} is at {amount}% or more, so this session uses {used}."),
    }
}

/// What to say when only the model changed.
pub fn switched_model(from: &str, to: &str) -> String {
    let from = if from.is_empty() { "The usual model" } else { from };
    format!("{from} has reached its own limit, so this session uses {to}.")
}

pub fn stuck(open: &Opening) -> String {
    format!(
        "{} has reached the amount for switching, and no other account can be used. Opening it anyway.",
        capital(&providers::said(&open.preferred))
    )
}
