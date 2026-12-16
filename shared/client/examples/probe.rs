//! Pairs from a pairing URI on standard input, subscribes and prints updates.

use std::io::{self, BufRead};

use glance_client::{ClientError, connect, pair};
use glance_protocol::{PairingOffer, ServerMessage, Topic};

#[tokio::main]
async fn main() -> Result<(), ClientError> {
    let count = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1);
    let mut line = String::new();
    let mut stdin = io::stdin().lock();
    stdin
        .read_line(&mut line)
        .map_err(|_| ClientError::Unreachable)?;
    let first = line.trim();
    let paired = match PairingOffer::parse(first) {
        Ok(offer) => pair(&offer, "Test probe").await?,
        Err(_) => {
            let mut code = String::new();
            stdin
                .read_line(&mut code)
                .map_err(|_| ClientError::Unreachable)?;
            glance_client::pair_typed(first, code.trim(), "Test probe").await?
        }
    };
    let mut connection = connect(&paired).await?;
    let topics: Vec<Topic> = connection
        .welcome
        .modules
        .iter()
        .flat_map(|module| module.topics.iter().cloned())
        .collect();
    connection.subscribe(&topics).await?;
    let mut printed = 0usize;
    while printed < count {
        match connection.next().await? {
            Some(ServerMessage::Update {
                topic,
                value,
                age_ms,
                ttl_ms,
            }) => {
                // Updates never contain a credential or code.
                println!("{topic} age={age_ms} ttl={ttl_ms} {value}");
                printed += 1;
            }
            Some(_) => {}
            None => break,
        }
    }
    Ok(())
}
