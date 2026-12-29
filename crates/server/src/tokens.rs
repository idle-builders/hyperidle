use hyperidle_domain::base64;

struct TokenRecord {
    token: String,
    identity: String,
    expires_at: u64,
}

/// Short-lived, single-use tokens for WebSocket upgrades.
pub struct Tokens {
    ttl_ms: u64,
    max: usize,
    records: Vec<TokenRecord>,
}

impl Default for Tokens {
    fn default() -> Self {
        Self::new(60_000, 1_000)
    }
}

impl Tokens {
    pub fn new(ttl_ms: u64, max: usize) -> Self {
        assert!(max > 0, "token capacity must be positive");
        Self {
            ttl_ms,
            max,
            records: Vec::new(),
        }
    }

    pub fn issue(&mut self, identity: String, now_ms: u64) -> std::io::Result<(String, u64)> {
        self.purge_expired(now_ms);

        let mut bytes = [0; 32];
        hyperidle_domain::random::fill(&mut bytes)?;
        let token = base64::encode_url(bytes);
        let expires_at = now_ms.saturating_add(self.ttl_ms);

        if self.records.len() == self.max {
            // The first minimum is the earliest insertion among equal expiries.
            let oldest = self
                .records
                .iter()
                .enumerate()
                .min_by_key(|(_, record)| record.expires_at)
                .unwrap()
                .0;
            self.records.remove(oldest);
        }

        self.records.push(TokenRecord {
            token: token.clone(),
            identity,
            expires_at,
        });
        Ok((token, expires_at))
    }

    pub fn consume(&mut self, token: &str, now_ms: u64) -> Option<String> {
        self.purge_expired(now_ms);
        let index = self
            .records
            .iter()
            .position(|record| crate::same_hash(record.token.as_bytes(), token.as_bytes()))?;
        Some(self.records.remove(index).identity)
    }

    fn purge_expired(&mut self, now_ms: u64) {
        self.records.retain(|record| record.expires_at > now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_token_encodes_32_bytes_and_preserves_empty_identity_once() {
        let mut tokens = Tokens::default();
        let (token, expires_at) = tokens.issue(String::new(), 100).unwrap();
        assert_eq!(expires_at, 60_100);
        assert_eq!(token.len(), 43);
        let url_safe = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
        assert!(token.bytes().all(url_safe), "{token}");
        assert_eq!(tokens.consume("unknown", 100), None);
        assert_eq!(tokens.consume(&token, 60_099), Some(String::new()));
        assert_eq!(tokens.consume(&token, 60_099), None);
    }

    #[test]
    fn consume_purges_expired_tokens_at_the_boundary() {
        let mut tokens = Tokens::new(10, 2);
        let (token, _) = tokens.issue("actor".into(), 0).unwrap();
        assert_eq!(tokens.consume("unknown", 10), None);
        assert_eq!(tokens.consume(&token, 9), None);
    }

    #[test]
    fn issue_purges_expired_tokens_before_evicting_live_tokens() {
        let mut tokens = Tokens::new(10, 2);
        let (expired, _) = tokens.issue("expired".into(), 0).unwrap();
        let (live, _) = tokens.issue("live".into(), 1).unwrap();
        let (new, _) = tokens.issue("new".into(), 10).unwrap();
        assert_eq!(tokens.consume(&expired, 9), None);
        assert_eq!(tokens.consume(&live, 10).as_deref(), Some("live"));
        assert_eq!(tokens.consume(&new, 10).as_deref(), Some("new"));
    }

    #[test]
    fn evicts_earliest_expiry_and_breaks_ties_by_insertion_order() {
        let mut tokens = Tokens::new(10, 3);
        let (later, _) = tokens.issue("later".into(), 5).unwrap();
        let (first, _) = tokens.issue("first".into(), 2).unwrap();
        let (second, _) = tokens.issue("second".into(), 2).unwrap();
        let (new, _) = tokens.issue("new".into(), 6).unwrap();
        assert_eq!(tokens.consume(&first, 6), None);
        assert_eq!(tokens.consume(&second, 6).as_deref(), Some("second"));
        assert_eq!(tokens.consume(&later, 6).as_deref(), Some("later"));
        assert_eq!(tokens.consume(&new, 6).as_deref(), Some("new"));
    }
}
