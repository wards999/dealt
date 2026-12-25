//! Checks that an Outlook mailbox can be reached: signs in through the browser
//! and prints the folder names. It reads no mail and saves nothing.
//!
//! build-windows run -p mailcore --example outlook_check -- <application ID>

use mailcore::auth::{ClientConfig, SignIn, MICROSOFT};
use mailcore::transport::http_client;
use mailcore::{outlook, Error, Result};
use std::time::Duration;

async fn check(id: &str) -> Result<()> {
    let config = ClientConfig::from_microsoft_id(id)?;
    let http = http_client()?;
    let attempt = SignIn::start(&MICROSOFT).await?;
    open::that_detached(attempt.url(&config)).map_err(|e| Error::invalid(format!("Could not open the browser: {e}")))?;
    println!("Sign in with your Outlook account in the browser that just opened.");
    println!("Waiting for up to ten minutes. If the browser shows an error, copy its text.");
    let list = outlook::check(&http, attempt, &config, Duration::from_secs(600)).await?;
    println!("Signed in, and it can be renewed without asking again. Your folders:");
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
        println!("It did not work: {}", outlook::explain(e));
        std::process::exit(1);
    }
}
