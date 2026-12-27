//! `buddy key`: the keys Buddy keeps in Windows Credential Manager.

use std::process::ExitCode;

use buddy_win::secret;

/// Buddy uses Gemini's; the others are from Buddy 1.0, and can be removed.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Service {
    Gemini,
    Openrouter,
    Openai,
    Groq,
    Nvidia,
    Custom,
}

impl Service {
    pub const ALL: [Self; 6] = [
        Self::Gemini,
        Self::Openrouter,
        Self::Openai,
        Self::Groq,
        Self::Nvidia,
        Self::Custom,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::Nvidia => "nvidia",
            Self::Openrouter => "openrouter",
            Self::Openai => "openai",
            Self::Groq => "groq",
            Self::Custom => "custom",
        }
    }
}

pub fn key_set(service: Service) -> ExitCode {
    let id = service.id();
    match secret::load(id) {
        Ok(Some(_)) => println!("A {id} key is stored already; the one you type replaces it."),
        Ok(None) => {}
        Err(e) => {
            eprintln!("buddy: {e}");
            return ExitCode::FAILURE;
        }
    }
    let key = match secret::read_hidden(&format!(
        "Paste or type your {id} API key (it stays hidden), then Enter: "
    )) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("buddy: {e}; nothing was stored");
            return ExitCode::FAILURE;
        }
    };
    if key.expose().chars().any(char::is_whitespace) {
        eprintln!("buddy: the key has spaces in it; nothing was stored");
        return ExitCode::FAILURE;
    }
    match secret::store(id, &key) {
        Ok(()) => {
            println!(
                "Stored in Windows Credential Manager as Buddy/{id} ({} characters).",
                key.expose().chars().count(),
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("buddy: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn key_status(service: Service) -> ExitCode {
    let id = service.id();
    match secret::load(id) {
        Ok(Some(_)) => println!("A {id} key is stored (Windows Credential Manager, Buddy/{id})."),
        Ok(None) => println!("No {id} key is stored. Add one with: buddy key set {id}"),
        Err(e) => {
            eprintln!("buddy: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

pub fn key_delete(service: Service) -> ExitCode {
    let id = service.id();
    match secret::delete(id) {
        Ok(true) => println!("The {id} key was removed."),
        Ok(false) => println!("No {id} key was stored."),
        Err(e) => {
            eprintln!("buddy: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// The Gemini Live models this key can use.
pub async fn live_models() -> Result<Vec<String>, String> {
    let key = secret::load("gemini")
        .map_err(|e| e.to_string())?
        .ok_or("no Gemini key is stored")?;
    let a = buddy_win::http::get(
        "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000",
        &[("x-goog-api-key", key.expose())],
        std::time::Duration::from_secs(20),
    )
    .await
    .map_err(|e| e.to_string())?;
    if a.status != 200 {
        return Err(format!("the service answered {}", a.status));
    }
    let v: serde_json::Value = serde_json::from_str(&a.body).map_err(|e| e.to_string())?;
    let talks = |m: &&serde_json::Value| {
        m["supportedGenerationMethods"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == "bidiGenerateContent"))
    };
    let mut names: Vec<String> = v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(talks)
        .filter_map(|m| m["name"].as_str())
        .map(|n| n.trim_start_matches("models/").to_owned())
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}
