//! Only the explicit Add a secret dialog uses these web key shapes.
use super::{LazyLock, Regex};

pub fn valid_key(name: &str) -> bool {
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").unwrap());
    KEY.is_match(name) && secret(name).is_none()
}

pub fn secret(text: &str) -> Option<(&str, &str)> {
    static ASSIGN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]{0,63})[ \t]*=[ \t]*(["']?)([^\s"'#]+)(["']?)(?:[ \t]*#.*)?$"#).unwrap());
    static SHAPES: LazyLock<Vec<(&str, Regex, &str)>> = LazyLock::new(|| [
        ("OPENROUTER_API_KEY", r"^(sk-or-v1-)[0-9a-f]{64}$", ""),
        ("ANTHROPIC_API_KEY", r"^(sk-ant-(?:api03|admin01)-)([A-Za-z0-9_-]{93})AA$", "alnum"),
        ("CLAUDE_CODE_OAUTH_TOKEN", r"^(sk-ant-oat01-)[A-Za-z0-9_-]{80,120}$", "alnum"),
        ("OPENAI_API_KEY", r"^(sk-(?:proj|svcacct|admin)-)(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})Rs3BlbkFJ(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})$", "alnum"),
        ("OPENAI_API_KEY", r"^(sk-)[A-Za-z0-9]{20}Rs3BlbkFJ[A-Za-z0-9]{20}$", "alnum"),
        ("GITHUB_TOKEN", r"^(gh[pousr]_)[A-Za-z0-9]{36}$", "alnum"),
        ("GITHUB_TOKEN", r"^(github_pat_)[A-Za-z0-9]{22}_[A-Za-z0-9]{59}$", "alnum"),
        ("GOOGLE_API_KEY", r"^(AIza)[0-9A-Za-z_-]{35}$", "alnum"),
        ("GROQ_API_KEY", r"^(gsk_)[A-Za-z0-9]{52}$", "alnum"),
        ("XAI_API_KEY", r"^(xai-)[A-Za-z0-9]{80}$", "alnum"),
        ("HF_TOKEN", r"^(hf_)[A-Za-z]{34}$", "letters"),
        ("PERPLEXITY_API_KEY", r"^(pplx-)[A-Za-z0-9]{48}$", "alnum"),
        ("REPLICATE_API_TOKEN", r"^(r8_)[A-Za-z0-9]{37}$", "alnum"),
        ("STRIPE_SECRET_KEY", r"^((?:sk|rk)_(?:live|test)_)[A-Za-z0-9]{24,247}$", "alnum"),
        ("NPM_TOKEN", r"^(npm_)[A-Za-z0-9]{36}$", "alnum"),
        ("LINEAR_API_KEY", r"^(lin_api_)[A-Za-z0-9]{40}$", "alnum"),
        ("SENDGRID_API_KEY", r"^(SG\.)[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}$", "alnum"),
        ("SLACK_TOKEN", r"^(xox[bp]-)\d{6,}-\d{6,}(?:-\d{6,})?-[A-Za-z0-9]{24,64}$", ""),
    ].into_iter().map(|(name, re, kind)| (name, Regex::new(re).unwrap(), kind)).collect());
    let text = text.trim();
    if text.is_empty() || text.len() > 512 { return None; }
    let assignment = ASSIGN.captures(text).filter(|c| c[2] == c[4]);
    let assigned = assignment.as_ref().and_then(|c| c.get(1)).map(|m| m.as_str());
    if let Some(name) = assigned {
        let name = name.to_ascii_uppercase();
        if ["NEXT_PUBLIC_", "NUXT_PUBLIC_", "EXPO_PUBLIC_", "PUBLIC_", "VITE_", "REACT_APP_", "VUE_APP_", "GATSBY_", "STORYBOOK_"].iter().any(|prefix| name.starts_with(prefix)) { return None; }
    }
    let value = assignment.as_ref().and_then(|c| c.get(3)).map_or(text, |m| m.as_str());
    for (name, re, kind) in SHAPES.iter() {
        let Some(m) = re.captures(value) else { continue };
        let body = m.get(2).map_or(&value[m.get(1)?.end()..], |m| m.as_str());
        if !kind.is_empty() && (!body.bytes().any(|b| b.is_ascii_lowercase()) || !body.as_bytes().windows(2).any(|w| w.iter().all(u8::is_ascii_uppercase))
            || *kind == "alnum" && !body.bytes().any(|b| b.is_ascii_digit())) { return None; }
        return Some((assigned.unwrap_or(name), value));
    }
    None
}
