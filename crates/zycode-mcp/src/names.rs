//! The name the model sees for an MCP tool (`tools.py` `public_name`).

use sha2::{Digest, Sha256};

pub const NAME_PREFIX: &str = "mcp__";
/// Several model providers take at most 64 characters in a function name.
pub const NAME_LIMIT: usize = 64;

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `name` cut to `NAME_LIMIT`, with a hash of the whole name at the end when it was cut. The
/// name is ASCII here, so a byte is a character.
fn fit(name: &str) -> String {
    if name.len() <= NAME_LIMIT {
        return name.to_string();
    }
    let digest = hex::encode(Sha256::digest(name.as_bytes()));
    format!("{}_{}", &name[..NAME_LIMIT - 9], &digest[..8])
}

/// The name of an MCP tool for the model: `mcp__<server>__<tool>`, cleaned and unique.
///
/// Characters outside `[a-zA-Z0-9_-]` become `_`. A name that is too long is cut, with a hash
/// at the end. Two tools that come out the same get `_2`, `_3`. The name is added to `taken`.
/// The prefix keeps an MCP tool from taking the place of a built-in one.
pub fn public_name(server: &str, tool: &str, taken: &mut Vec<String>) -> String {
    let base = format!("{NAME_PREFIX}{}__{}", clean(server), clean(tool));
    let mut candidate = fit(&base);
    let mut number = 2;
    while taken.contains(&candidate) {
        candidate = fit(&format!("{base}_{number}"));
        number += 1;
    }
    taken.push(candidate.clone());
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let mut taken = Vec::new();
        assert_eq!(public_name("files", "read", &mut taken), "mcp__files__read");
        assert_eq!(
            public_name("my server", "do.it/now", &mut Vec::new()),
            "mcp__my_server__do_it_now"
        );
        assert_eq!(public_name("é", "tool", &mut Vec::new()), "mcp_____tool");
        let mut taken = Vec::new();
        let names: Vec<String> = ["a.b", "a/b", "a b"]
            .iter()
            .map(|t| public_name("s", t, &mut taken))
            .collect();
        assert_eq!(names, ["mcp__s__a_b", "mcp__s__a_b_2", "mcp__s__a_b_3"]);
        let long = public_name("s", &"t".repeat(200), &mut Vec::new());
        let other = public_name("s", &format!("{}u", "t".repeat(199)), &mut Vec::new());
        assert_eq!((long.len(), other.len()), (NAME_LIMIT, NAME_LIMIT));
        assert_ne!(long, other);
        let mut taken = Vec::new();
        let first = public_name("s", &"t".repeat(200), &mut taken);
        let second = public_name("s", &"t".repeat(200), &mut taken);
        assert_ne!(first, second);
        assert!(second.len() <= NAME_LIMIT);
    }
}
