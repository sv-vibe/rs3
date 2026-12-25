//! Resolve numbers in the thread's repository and URLs only in its environment.
use rs3_wire::generated::RepositoryIdentity;
use url::{Position, Url};

#[derive(Clone, Debug, PartialEq)]
pub struct Repository {
    pub project: String,
    pub base: String,
    pub host: String,
    pub path: String,
}

impl Repository {
    pub fn from_identity(project: String, identity: &RepositoryIdentity) -> Option<Self> {
        let remote = identity.web_url.as_ref().unwrap_or(&identity.locator.remote_url);
        let mut url = Url::parse(remote).ok().or_else(|| {
            let (host, path) = remote.split_once(':')?;
            Url::parse(&format!("https://{}/{path}", host.rsplit('@').next()?)).ok()
        })?;
        let path = url.path().trim_matches('/').trim_end_matches(".git").to_owned();
        if !path.contains('/') || url.host_str().is_none() { return None; }
        let base = if matches!(url.scheme(), "https" | "http") {
            url.set_username("").ok()?;
            url.set_password(None).ok()?;
            format!("{}/{}", &url[..Position::BeforePath], path)
        } else {
            format!("https://{}/{path}", url.host_str()?)
        };
        let parsed = Url::parse(&base).ok()?;
        let host = parsed[Position::BeforeHost..Position::AfterPort].to_owned();
        let path = identity.display_name.clone().unwrap_or(path);
        Some(Self { project, base, host, path })
    }
}

pub fn resolve(input: &str, own: &str, repos: &[Repository]) -> Result<(Repository, i64), &'static str> {
    let invalid = "Use a merge request URL, 123, or #123.";
    let input = input.trim();
    let input = input.strip_prefix("glab mr checkout ").unwrap_or(input).trim_matches(['\'', '"']);
    let (repo, digits) = if let Ok(url) = Url::parse(input) {
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() { return Err(invalid); }
        let (path, tail) = url.path().rsplit_once("/-/merge_requests/").ok_or(invalid)?;
        let path = path.trim_start_matches('/');
        if !path.contains('/') || path.split('/').any(str::is_empty) { return Err(invalid); }
        let host = &url[Position::BeforeHost..Position::AfterPort];
        let base = format!("{}/{}", &url[..Position::BeforePath], path);
        let mut on_host = repos.iter().filter(|repo| repo.host.eq_ignore_ascii_case(host));
        let project = on_host.clone().find(|repo| repo.path.eq_ignore_ascii_case(path))
            .or_else(|| on_host.clone().find(|repo| repo.project == own)).or_else(|| on_host.next())
            .map_or_else(|| own.to_owned(), |repo| repo.project.clone());
        let repo = Repository { project, base, host: host.into(), path: path.into() };
        (repo, tail.split('/').next().unwrap_or_default().to_owned())
    } else {
        let repo = repos.iter().find(|repo| repo.project == own).ok_or("Paste the full merge request URL. This thread has no repository to resolve the number against.")?;
        (repo.clone(), input.strip_prefix('#').unwrap_or(input).to_owned())
    };
    if !digits.bytes().all(|c| c.is_ascii_digit()) { return Err(invalid); }
    let number = digits.parse::<i64>().ok().filter(|n| (1..=9_007_199_254_740_991).contains(n)).ok_or(invalid)?;
    Ok((repo, number))
}
