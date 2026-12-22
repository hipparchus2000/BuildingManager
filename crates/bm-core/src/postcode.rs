
use std::fmt;

// ---------------------------------------------------------------- postcode

/// A validated, normalised UK postcode, e.g. `SW1A 1AA`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Postcode {
    pub outward: String, // e.g. "SW1A"
    pub inward: String,  // e.g. "1AA"
}

impl Postcode {
    /// Parse and normalise. Accepts any case, with or without the space.
    /// Validates the shape (not existence — that is postcodes.io's job).
    pub fn parse(raw: &str) -> Result<Postcode, String> {
        let compact: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if compact.len() < 5 || compact.len() > 7 {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        let (outward, inward) = compact.split_at(compact.len() - 3);
        // Inward: digit + two letters (excluding C,I,K,M,O,V in practice;
        // shape check is enough for the wizard).
        let ib: Vec<char> = inward.chars().collect();
        if !ib[0].is_ascii_digit() || !ib[1].is_ascii_alphabetic() || !ib[2].is_ascii_alphabetic() {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        // Outward: 1–2 letters, a digit, optional letter/digit.
        let ob: Vec<char> = outward.chars().collect();
        let letters = ob.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        if letters == 0
            || letters > 2
            || ob.len() <= letters
            || !ob[letters].is_ascii_digit()
            || !ob[letters..].iter().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        Ok(Postcode {
            outward: outward.to_string(),
            inward: inward.to_string(),
        })
    }

    /// Area letters only, e.g. "SY" — coarse region for tariff/weather hints.
    pub fn area(&self) -> &str {
        let n = self
            .outward
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        &self.outward[..n]
    }
}

impl fmt::Display for Postcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.outward, self.inward)
    }
}

