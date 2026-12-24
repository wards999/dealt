use crate::{Error, Result};
use mail_parser::MessageParser;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

impl Address {
    pub fn new(name: &str, email: &str) -> Self {
        let name = name.trim();
        Address {
            name: (!name.is_empty() && name != email).then(|| name.to_string()),
            email: email.to_string(),
        }
    }

    pub fn same_mailbox(&self, email: &str) -> bool {
        self.email.eq_ignore_ascii_case(email)
    }

    /// What a mail list shows: the name if there is one, else the address.
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.email)
    }
}

/// The form used in an address field, quoted when the name needs it.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            None => f.write_str(&self.email),
            Some(name) => {
                let plain = name
                    .chars()
                    .all(|c| c.is_alphanumeric() || " '-_".contains(c));
                if plain {
                    write!(f, "{name} <{}>", self.email)
                } else {
                    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                    write!(f, "\"{escaped}\" <{}>", self.email)
                }
            }
        }
    }
}

pub fn format_list(list: &[Address]) -> String {
    list.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ")
}

/// Replaces control characters, so no header value can start a new line.
pub fn single_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Reads an address header from a received message. Lenient: anything that is
/// not a usable address is dropped.
pub fn parse_header(value: &str) -> Vec<Address> {
    parse_raw(value)
        .into_iter()
        .filter(|a| a.email.contains('@'))
        .collect()
}

/// Reads what the user typed in To, Cc or Bcc. Strict: a typo is an error, not
/// a silently missing recipient.
pub fn parse_typed(value: &str) -> Result<Vec<Address>> {
    let mut value = single_line(value);
    if !value.contains('"') && !value.contains(':') {
        value = value.replace(';', ",");
    }
    let value = value.trim_matches(|c: char| c == ',' || c.is_whitespace());
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let list = parse_raw(value);
    if list.is_empty() {
        return Err(Error::invalid(format!("“{value}” is not an email address")));
    }
    for address in &list {
        if !looks_valid(&address.email) {
            let shown = if address.email.is_empty() {
                address.name.as_deref().unwrap_or(value)
            } else {
                &address.email
            };
            return Err(Error::invalid(format!("“{shown}” is not an email address")));
        }
    }
    // Every @ outside a quoted name belongs to one address. If the counts
    // differ, the parser joined or skipped something.
    let mut quoted = false;
    let ats = value
        .chars()
        .filter(|c| {
            if *c == '"' {
                quoted = !quoted;
            }
            *c == '@' && !quoted
        })
        .count();
    if ats != list.len() {
        return Err(Error::invalid(format!(
            "Check the addresses in “{value}”: separate them with commas"
        )));
    }
    Ok(list)
}

fn parse_raw(value: &str) -> Vec<Address> {
    let raw = format!("To: {}\r\n\r\n", single_line(value));
    let Some(message) = MessageParser::new().parse_headers(raw.as_bytes()) else {
        return Vec::new();
    };
    message
        .to()
        .into_iter()
        .flat_map(|list| list.mailboxes())
        .map(|m| Address::new(m.name().unwrap_or(""), m.address().unwrap_or("").trim()))
        .filter(|a| !a.email.is_empty() || a.name.is_some())
        .collect()
}

fn looks_valid(email: &str) -> bool {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    let bad = |c: char| c.is_whitespace() || c.is_control() || "<>,;:()[]\"\\@".contains(c);
    !local.is_empty()
        && !domain.is_empty()
        && !local.contains(bad)
        && !domain.contains(bad)
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && domain.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_names_quotes_and_groups() {
        let list = parse_header(r#""Doe, Jane" <jane@example.com>, bob@example.com, Team: a@x.org, b@x.org;"#);
        let emails: Vec<_> = list.iter().map(|a| a.email.as_str()).collect();
        assert_eq!(emails, ["jane@example.com", "bob@example.com", "a@x.org", "b@x.org"]);
        assert_eq!(list[0].name.as_deref(), Some("Doe, Jane"));
    }

    #[test]
    fn formatting_survives_a_round_trip() {
        for name in ["Jane Doe", "Doe, Jane", r#"Jane "JD" Doe"#, "Åsa Öberg", r"back\slash"] {
            let a = Address::new(name, "x@example.com");
            assert_eq!(parse_typed(&a.to_string()).unwrap(), vec![a], "{name}");
        }
    }

    #[test]
    fn typed_addresses_are_strict() {
        assert_eq!(parse_typed("a@x.com; b@y.com,").unwrap().len(), 2);
        assert!(parse_typed("").unwrap().is_empty());
        for bad in ["bob", "bob, a@x.com", "a@x.com b@y.com", "a@", "@x.com", "a@localhost", "a@x..com"] {
            assert!(parse_typed(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn typed_addresses_cannot_add_headers() {
        let list = parse_typed("a@x.com\r\nBcc: evil@x.com");
        assert!(list.is_err() || list.unwrap().iter().all(|a| !a.to_string().contains('\n')));
    }
}
