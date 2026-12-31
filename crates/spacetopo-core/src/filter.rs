use std::time::{SystemTime, UNIX_EPOCH};

use crate::node::{NodeId, SizeMode};
use crate::tree::DiskTree;

#[derive(Debug, Clone, Default)]
pub struct FilterQuery {
    pub raw: String,
    pub include_exts: Vec<String>,
    pub include_terms: Vec<String>,
    pub exclude_terms: Vec<String>,
    pub min_bytes: Option<u64>,
    pub max_bytes: Option<u64>,
    pub min_age_secs: Option<i64>,
}

impl FilterQuery {
    pub fn parse(input: &str) -> Self {
        let mut q = FilterQuery {
            raw: input.trim().to_string(),
            ..Default::default()
        };
        if q.raw.is_empty() {
            return q;
        }

        for token in q.raw.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("ext:") {
                for ext in rest.split(',').filter(|s| !s.is_empty()) {
                    q.include_exts.push(ext.trim_start_matches('.').to_string());
                }
            } else if let Some(rest) = lower.strip_prefix("*.") {
                if !rest.is_empty() {
                    q.include_exts.push(rest.to_string());
                }
            } else if let Some(rest) = lower.strip_prefix('>') {
                if let Some(b) = parse_size_spec(rest) {
                    q.min_bytes = Some(b);
                }
            } else if let Some(rest) = lower.strip_prefix('<') {
                if let Some(b) = parse_size_spec(rest) {
                    q.max_bytes = Some(b);
                }
            } else if let Some(rest) = lower.strip_prefix("age:>") {
                if let Some(secs) = parse_duration_secs(rest) {
                    q.min_age_secs = Some(secs);
                }
            } else if let Some(rest) = lower.strip_prefix('-') {
                if !rest.is_empty() {
                    q.exclude_terms.push(rest.to_string());
                }
            } else {
                q.include_terms.push(lower);
            }
        }
        q
    }

    pub fn is_empty(&self) -> bool {
        self.include_exts.is_empty()
            && self.include_terms.is_empty()
            && self.exclude_terms.is_empty()
            && self.min_bytes.is_none()
            && self.max_bytes.is_none()
            && self.min_age_secs.is_none()
    }

    pub fn matches(&self, tree: &DiskTree, id: NodeId, size_mode: SizeMode) -> bool {
        if self.is_empty() {
            return true;
        }
        let node = tree.node(id);
        let name_lower = tree.node_name(id).to_ascii_lowercase();

        for ex in &self.exclude_terms {
            if name_lower.contains(ex) {
                return false;
            }
        }

        let sz = node.size(size_mode);
        if let Some(min) = self.min_bytes {
            if sz < min {
                return false;
            }
        }
        if let Some(max) = self.max_bytes {
            if sz > max {
                return false;
            }
        }

        if let Some(min_age) = self.min_age_secs {
            if node.modified_ts > 0 {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if now.saturating_sub(node.modified_ts) < min_age {
                    return false;
                }
            }
        }

        if !self.include_exts.is_empty() {
            if node.is_dir() {
                return false;
            }
            let ext = tree
                .extensions
                .get(node.ext_id as usize)
                .map(|s| s.as_str())
                .unwrap_or("");
            if !self.include_exts.iter().any(|e| e == ext) {
                return false;
            }
        }

        for term in &self.include_terms {
            if !name_lower.contains(term) {
                return false;
            }
        }

        true
    }
}

fn parse_size_spec(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num_str, mult) = if let Some(n) = s.strip_suffix("tb").or_else(|| s.strip_suffix('t')) {
        (n, 1024u64 * 1024 * 1024 * 1024)
    } else if let Some(n) = s.strip_suffix("gb").or_else(|| s.strip_suffix('g')) {
        (n, 1024u64 * 1024 * 1024)
    } else if let Some(n) = s.strip_suffix("mb").or_else(|| s.strip_suffix('m')) {
        (n, 1024u64 * 1024)
    } else if let Some(n) = s.strip_suffix("kb").or_else(|| s.strip_suffix('k')) {
        (n, 1024u64)
    } else if let Some(n) = s.strip_suffix('b') {
        (n, 1u64)
    } else {
        (s, 1u64)
    };
    let v: f64 = num_str.trim().parse().ok()?;
    if v < 0.0 {
        return None;
    }
    Some((v * mult as f64) as u64)
}

fn parse_duration_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    let (num_str, mult) = if let Some(n) = s.strip_suffix('y') {
        (n, 365i64 * 86400)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 30i64 * 86400)
    } else if let Some(n) = s.strip_suffix('w') {
        (n, 7i64 * 86400)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86400i64)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600i64)
    } else {
        (s, 86400i64)
    };
    let v: i64 = num_str.trim().parse().ok()?;
    Some(v.saturating_mul(mult))
}
