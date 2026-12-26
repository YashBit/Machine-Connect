//! The API server: lg-runtime plus lg-api. It serves the agent's routes (admission,
//! milestone 8), the organisation's (milestone 6) and `/healthz`, over one database.
//!
//! ```text
//! liquid-gate-api [serve]
//! liquid-gate-api admin create-organisation <name> <owner-email> [--test]
//! liquid-gate-api admin create-api-key <organisation-id> <label> [--test]
//! liquid-gate-api admin revoke-api-key <api-key-id>
//! liquid-gate-api admin setup-canton
//! ```
//!
//! Settings come from the environment (`lg_runtime::Config`, listed in `dev/README.md`).
//! An API key is printed once, when it is made, and stored nowhere.

use std::process::ExitCode;

use lg_runtime::{Config, KeyMode, admin};

const USAGE: &str = "usage: liquid-gate-api [serve]
       liquid-gate-api admin create-organisation <name> <owner-email> [--test]
       liquid-gate-api admin create-api-key <organisation-id> <label> [--test]
       liquid-gate-api admin revoke-api-key <api-key-id>
       liquid-gate-api admin setup-canton";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("liquid-gate-api: {error}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = match args.first().map(String::as_str) {
        None | Some("serve") => serve(&config).await,
        Some("admin") => run_admin(&config, args.get(1..).unwrap_or_default()).await,
        Some(_) => Err(USAGE.to_owned()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("liquid-gate-api: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(config: &Config) -> Result<(), String> {
    let (organisation, agent) = lg_runtime::engines(config)
        .await
        .map_err(|e| e.to_string())?;
    let app = lg_api::app(organisation, agent);
    let listener = tokio::net::TcpListener::bind(&config.listen)
        .await
        .map_err(|e| format!("can't listen on {}: {e}", config.listen))?;
    eprintln!("liquid-gate-api: listening on {}", config.listen);
    axum::serve(listener, app).await.map_err(|e| e.to_string())
}

async fn run_admin(config: &Config, args: &[String]) -> Result<(), String> {
    let mode = if args.iter().any(|arg| arg == "--test") {
        KeyMode::Test
    } else {
        KeyMode::Live
    };
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|arg| *arg != "--test")
        .collect();
    let issued = match words.as_slice() {
        ["create-organisation", name, owner_email] => {
            admin::create_organisation(config, name, owner_email, mode).await
        }
        ["create-api-key", organisation_id, label] => {
            admin::create_api_key(config, organisation_id, label, mode).await
        }
        ["revoke-api-key", api_key_id] => {
            return match admin::revoke_api_key(config, api_key_id).await {
                Ok(true) => {
                    println!("revoked {api_key_id}");
                    Ok(())
                }
                Ok(false) => Err(format!("no live API key {api_key_id}")),
                Err(error) => Err(error.to_string()),
            };
        }
        ["setup-canton"] => {
            let contract = admin::setup_canton(config)
                .await
                .map_err(|error| error.to_string())?;
            println!("transfer_with_fee_contract {contract}");
            println!("instrument CC");
            return Ok(());
        }
        _ => return Err(USAGE.to_owned()),
    }
    .map_err(|e| e.to_string())?;
    println!("organisation_id {}", issued.organisation_id);
    println!("api_key_id {}", issued.api_key_id);
    println!("api_key {}", issued.api_key);
    eprintln!("The API key is shown once and stored nowhere: keep it safe now.");
    Ok(())
}
