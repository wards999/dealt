//! Checks that an Outlook mailbox can be reached: signs in through the browser
//! and prints the folder names. It reads no mail and saves nothing.
//!
//! build-windows run -p mailcore --example outlook_check -- <application ID>

use mailcore::auth::{refresh, ClientConfig, SignIn, MICROSOFT, MICROSOFT_TOKEN_URL};
use mailcore::outlook::{folders, API};
use mailcore::transport::http_client;
use mailcore::{Error, Result};
use std::time::Duration;

async fn check(id: &str) -> Result<()> {
    let config = ClientConfig::from_microsoft_id(id)?;
    let http = http_client()?;
    let attempt = SignIn::start(&MICROSOFT).await?;
    open::that_detached(attempt.url(&config)).map_err(|e| Error::invalid(format!("Could not open the browser: {e}")))?;
    println!("Sign in with your Outlook account in the browser that just opened.");
    println!("Waiting for up to ten minutes. If the browser shows an error, copy its text.");
    let tokens = attempt.finish(&http, MICROSOFT_TOKEN_URL, &config, Duration::from_secs(600)).await?;
    println!("1. Signed in.");
    let lasting = tokens.refresh_token.expect("finish checks this");
    let again = refresh(&MICROSOFT, &http, MICROSOFT_TOKEN_URL, &config, &lasting).await?;
    println!("2. The sign-in can be renewed without asking again.");
    let list = folders(&http, API, &again.access_token).await?;
    println!("3. Your folders:");
    for f in list {
        println!("   {} ({} mails, {} unread)", f.display_name, f.total_item_count, f.unread_item_count);
    }
    println!("Everything works. Nothing was saved.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let Some(id) = std::env::args().nth(1) else {
        println!("Give the application ID from the registration page.");
        std::process::exit(2);
    };
    if let Err(e) = check(&id).await {
        // The general errors speak of Google; this is about Microsoft.
        println!("It did not work: {}", match e {
            Error::Network(m) => format!("could not reach Microsoft ({m})"),
            Error::Api(m) => format!("Microsoft refused: {m}"),
            other => other.to_string(),
        });
        std::process::exit(1);
    }
}
