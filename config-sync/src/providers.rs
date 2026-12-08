//! Provider-specific repository APIs. Git history and the data format remain
//! owned by the shared libgit2 engine in the parent module.

use crate::{default_credential_provider, CredentialProvider, ProviderKind, Result, SyncError};
use reqwest::{blocking::Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PROVIDER_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepositoryChoice {
    pub name: String,
    pub clone_url: String,
    pub git_username: Option<String>,
    pub private: bool,
}

/// Adapter API for account authentication and repository discovery/creation.
/// The token parameter is a keyring entry name; secret material never crosses
/// into this type or gets serialized into [`RemoteProfile`].
pub trait ProviderAdapter {
    fn kind(&self) -> ProviderKind;
    fn api_base(&self) -> &str;
    fn list_repositories(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
    ) -> Result<Vec<RepositoryChoice>>;
    fn create_private_repository(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<RepositoryChoice>;
}

#[derive(Clone, Debug)]
pub struct GithubAdapter(ApiProvider);
#[derive(Clone, Debug)]
pub struct GiteeAdapter(ApiProvider);
#[derive(Clone, Debug)]
pub struct GitlabAdapter(ApiProvider);
#[derive(Clone, Debug)]
pub struct GiteaAdapter(ApiProvider);
#[derive(Clone, Debug)]
pub struct ForgejoAdapter(ApiProvider);
#[derive(Clone, Debug)]
pub struct BitbucketAdapter(ApiProvider);

/// Distinct provider adapters share transport helpers while keeping service
/// authentication headers, API paths, and repository semantics independent.
#[derive(Clone, Debug)]
pub enum ProviderAdapterSet {
    Github(GithubAdapter),
    Gitee(GiteeAdapter),
    Gitlab(GitlabAdapter),
    Gitea(GiteaAdapter),
    Forgejo(ForgejoAdapter),
    Bitbucket(BitbucketAdapter),
}

impl ProviderAdapterSet {
    pub fn new(
        kind: ProviderKind,
        api_base: Option<&str>,
        namespace: Option<&str>,
    ) -> Option<Self> {
        Self::new_with_credentials(kind, api_base, namespace, default_credential_provider())
    }

    pub fn new_with_credentials(
        kind: ProviderKind,
        api_base: Option<&str>,
        namespace: Option<&str>,
        credentials: Arc<dyn CredentialProvider>,
    ) -> Option<Self> {
        let api = if let Some(base) = api_base.filter(|base| !base.is_empty()) {
            ApiProvider::self_hosted(kind, base, Arc::clone(&credentials))?
        } else if kind == ProviderKind::Bitbucket {
            ApiProvider::bitbucket(namespace?, Arc::clone(&credentials))
        } else {
            ApiProvider::hosted(kind, Arc::clone(&credentials))?
        };
        Some(match kind {
            ProviderKind::Github => Self::Github(GithubAdapter(api)),
            ProviderKind::Gitee => Self::Gitee(GiteeAdapter(api)),
            ProviderKind::Gitlab => Self::Gitlab(GitlabAdapter(api)),
            ProviderKind::Gitea => Self::Gitea(GiteaAdapter(api)),
            ProviderKind::Forgejo => Self::Forgejo(ForgejoAdapter(api)),
            ProviderKind::Bitbucket => Self::Bitbucket(BitbucketAdapter(api)),
            _ => return None,
        })
    }
}

macro_rules! delegate_provider {
    ($adapter:ident) => {
        impl ProviderAdapter for $adapter {
            fn kind(&self) -> ProviderKind {
                self.0.kind()
            }
            fn api_base(&self) -> &str {
                self.0.api_base()
            }
            fn list_repositories(
                &self,
                credential_entry: &str,
                namespace: Option<&str>,
            ) -> Result<Vec<RepositoryChoice>> {
                self.0.list_repositories(credential_entry, namespace)
            }
            fn create_private_repository(
                &self,
                credential_entry: &str,
                namespace: Option<&str>,
                name: &str,
            ) -> Result<RepositoryChoice> {
                self.0
                    .create_private_repository(credential_entry, namespace, name)
            }
        }
    };
}

delegate_provider!(GithubAdapter);
delegate_provider!(GiteeAdapter);
delegate_provider!(GitlabAdapter);
delegate_provider!(GiteaAdapter);
delegate_provider!(ForgejoAdapter);
delegate_provider!(BitbucketAdapter);

impl ProviderAdapter for ProviderAdapterSet {
    fn kind(&self) -> ProviderKind {
        match self {
            Self::Github(a) => a.kind(),
            Self::Gitee(a) => a.kind(),
            Self::Gitlab(a) => a.kind(),
            Self::Gitea(a) => a.kind(),
            Self::Forgejo(a) => a.kind(),
            Self::Bitbucket(a) => a.kind(),
        }
    }
    fn api_base(&self) -> &str {
        match self {
            Self::Github(a) => a.api_base(),
            Self::Gitee(a) => a.api_base(),
            Self::Gitlab(a) => a.api_base(),
            Self::Gitea(a) => a.api_base(),
            Self::Forgejo(a) => a.api_base(),
            Self::Bitbucket(a) => a.api_base(),
        }
    }
    fn list_repositories(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
    ) -> Result<Vec<RepositoryChoice>> {
        match self {
            Self::Github(a) => a.list_repositories(credential_entry, namespace),
            Self::Gitee(a) => a.list_repositories(credential_entry, namespace),
            Self::Gitlab(a) => a.list_repositories(credential_entry, namespace),
            Self::Gitea(a) => a.list_repositories(credential_entry, namespace),
            Self::Forgejo(a) => a.list_repositories(credential_entry, namespace),
            Self::Bitbucket(a) => a.list_repositories(credential_entry, namespace),
        }
    }
    fn create_private_repository(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<RepositoryChoice> {
        match self {
            Self::Github(a) => a.create_private_repository(credential_entry, namespace, name),
            Self::Gitee(a) => a.create_private_repository(credential_entry, namespace, name),
            Self::Gitlab(a) => a.create_private_repository(credential_entry, namespace, name),
            Self::Gitea(a) => a.create_private_repository(credential_entry, namespace, name),
            Self::Forgejo(a) => a.create_private_repository(credential_entry, namespace, name),
            Self::Bitbucket(a) => a.create_private_repository(credential_entry, namespace, name),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ApiProvider {
    kind: ProviderKind,
    api_base: String,
    workspace: Option<String>,
    credentials: Arc<dyn CredentialProvider>,
}

impl ApiProvider {
    pub fn hosted(kind: ProviderKind, credentials: Arc<dyn CredentialProvider>) -> Option<Self> {
        let api_base = match kind {
            ProviderKind::Github => "https://api.github.com",
            ProviderKind::Gitee => "https://gitee.com/api/v5",
            ProviderKind::Gitlab => "https://gitlab.com/api/v4",
            ProviderKind::Bitbucket => "https://api.bitbucket.org/2.0",
            _ => return None,
        };
        Some(Self {
            kind,
            api_base: api_base.into(),
            workspace: None,
            credentials,
        })
    }

    pub fn self_hosted(
        kind: ProviderKind,
        api_base: impl Into<String>,
        credentials: Arc<dyn CredentialProvider>,
    ) -> Option<Self> {
        if !matches!(
            kind,
            ProviderKind::Gitlab | ProviderKind::Gitea | ProviderKind::Forgejo
        ) {
            return None;
        }
        let api_base = api_base.into();
        let parsed = Url::parse(&api_base).ok()?;
        if parsed.scheme() != "https"
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return None;
        }
        Some(Self {
            kind,
            api_base: api_base.trim_end_matches('/').to_owned(),
            workspace: None,
            credentials,
        })
    }

    pub fn bitbucket(
        workspace: impl Into<String>,
        credentials: Arc<dyn CredentialProvider>,
    ) -> Self {
        Self {
            kind: ProviderKind::Bitbucket,
            api_base: "https://api.bitbucket.org/2.0".into(),
            workspace: Some(workspace.into()),
            credentials,
        }
    }

    fn client(&self, credential_entry: &str) -> Result<(Client, String)> {
        if !wowtype_platform_policy::NetworkPolicy::current().allows_network() {
            return Err(SyncError::PlatformOffline);
        }
        let token = self.credentials.get(credential_entry)?;
        let client = Client::builder()
            .user_agent("WowType/0.1 config-sync")
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| {
                SyncError::Provider(format!(
                    "could not prepare provider request: {}",
                    e.without_url()
                ))
            })?;
        Ok((client, token))
    }

    fn request(
        &self,
        builder: reqwest::blocking::RequestBuilder,
        token: &str,
    ) -> reqwest::blocking::RequestBuilder {
        match self.kind {
            ProviderKind::Gitlab => builder.header("PRIVATE-TOKEN", token),
            ProviderKind::Gitee => builder.header("Authorization", format!("token {token}")),
            ProviderKind::Gitea | ProviderKind::Forgejo => {
                builder.header("Authorization", format!("token {token}"))
            }
            _ => builder.bearer_auth(token),
        }
    }

    fn send_json(&self, builder: reqwest::blocking::RequestBuilder, token: &str) -> Result<Value> {
        let response = self.request(builder, token).send().map_err(|e| {
            SyncError::Provider(format!("provider request failed: {}", e.without_url()))
        })?;
        let status = response.status();
        if !status.is_success() {
            // Do not echo response bodies or request details; either may include
            // service diagnostics or user-controlled remote information.
            return Err(SyncError::Provider(format!(
                "provider returned HTTP {}",
                status.as_u16()
            )));
        }
        response.json().map_err(|e| {
            SyncError::Provider(format!(
                "provider returned an invalid response: {}",
                e.without_url()
            ))
        })
    }

    fn repo_choice(&self, value: &Value, username: Option<&str>) -> Result<RepositoryChoice> {
        let name = value
            .get("full_name")
            .or_else(|| value.get("path_with_namespace"))
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let clone_url = value
            .get("clone_url")
            .or_else(|| value.get("http_url_to_repo"))
            .or_else(|| {
                value
                    .get("links")
                    .and_then(|links| links.get("clone"))
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items
                            .iter()
                            .find(|item| item.get("name").and_then(Value::as_str) == Some("https"))
                            .and_then(|item| item.get("href"))
                    })
            })
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let private = value
            .get("private")
            .and_then(Value::as_bool)
            .or_else(|| value.get("is_private").and_then(Value::as_bool))
            .or_else(|| {
                value
                    .get("visibility")
                    .and_then(Value::as_str)
                    .map(|visibility| visibility == "private")
            })
            .unwrap_or(false);
        if name.is_empty() || clone_url.is_empty() {
            return Err(SyncError::Provider(
                "provider response omitted repository details".into(),
            ));
        }
        Ok(RepositoryChoice {
            name,
            clone_url,
            git_username: self.git_clone_username(username),
            private,
        })
    }

    fn git_username(
        &self,
        client: &Client,
        token: &str,
        deadline: Option<Instant>,
    ) -> Result<Option<String>> {
        if self.kind != ProviderKind::Gitee {
            return Ok(None);
        }
        let mut request = client.get(format!("{}/user", self.api_base));
        if let Some(deadline) = deadline {
            request = request.timeout(Self::remaining(deadline)?.min(PROVIDER_REQUEST_TIMEOUT));
        }
        let account = self.send_json(request, token)?;
        account
            .get("login")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .map(Some)
            .ok_or_else(|| {
                SyncError::Provider(
                    "Gitee did not return the account name needed for Git over HTTPS".into(),
                )
            })
    }

    fn gitlab_namespace_id(
        &self,
        client: &Client,
        token: &str,
        namespace: &str,
        deadline: Option<Instant>,
    ) -> Result<u64> {
        let mut url = Url::parse(&format!("{}/", self.api_base))
            .map_err(|_| SyncError::Provider("invalid GitLab API address".into()))?;
        url.path_segments_mut()
            .map_err(|_| SyncError::Provider("invalid GitLab API address".into()))?
            .pop_if_empty()
            .push("groups")
            .push(namespace);
        let mut request = client.get(url);
        if let Some(deadline) = deadline {
            request = request.timeout(Self::remaining(deadline)?.min(PROVIDER_REQUEST_TIMEOUT));
        }
        let group = self.send_json(request, token)?;
        group
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| SyncError::Provider("GitLab did not return the selected group".into()))
    }

    fn namespace(&self, requested: Option<&str>) -> Option<String> {
        requested
            .map(str::to_owned)
            .or_else(|| self.workspace.clone())
    }

    fn pagination_url(initial: &Url, next: &str) -> Result<Url> {
        let url = initial.join(next).map_err(|_| {
            SyncError::Provider("provider returned an invalid pagination link".into())
        })?;
        if url.scheme() != "https"
            || url.origin() != initial.origin()
            || url.path() != initial.path()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(SyncError::Provider(
                "provider returned an unsafe pagination link".into(),
            ));
        }
        Ok(url)
    }

    fn git_clone_username(&self, account_username: Option<&str>) -> Option<String> {
        Some(
            match self.kind {
                ProviderKind::Github => "x-access-token",
                ProviderKind::Gitee => account_username.unwrap_or("oauth2"),
                ProviderKind::Gitlab => "oauth2",
                ProviderKind::Gitea | ProviderKind::Forgejo => "token",
                ProviderKind::Bitbucket => "x-token-auth",
                _ => return None,
            }
            .to_owned(),
        )
    }
}

impl ApiProvider {
    fn remaining(deadline: Instant) -> Result<Duration> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| SyncError::Provider("provider repository listing timed out".into()))
    }

    fn list_repositories_with_timeout(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
        timeout: Duration,
    ) -> Result<Vec<RepositoryChoice>> {
        let deadline = Instant::now() + timeout;
        let (client, token) = self.client(credential_entry)?;
        let path = match self.kind {
            ProviderKind::Github => match self.namespace(namespace) {
                Some(owner) => format!("/orgs/{owner}/repos?per_page=100"),
                None => "/user/repos?per_page=100".into(),
            },
            ProviderKind::Gitee => match self.namespace(namespace) {
                Some(owner) => format!("/orgs/{owner}/repos?per_page=100"),
                None => "/user/repos?per_page=100".into(),
            },
            ProviderKind::Gitlab => match self.namespace(namespace) {
                Some(group) => {
                    let group_id =
                        self.gitlab_namespace_id(&client, &token, &group, Some(deadline))?;
                    format!("/groups/{group_id}/projects?visibility=private&per_page=100&include_subgroups=true&with_shared=false")
                }
                None => "/projects?membership=true&visibility=private&per_page=100".into(),
            },
            ProviderKind::Gitea | ProviderKind::Forgejo => match self.namespace(namespace) {
                Some(owner) => format!("/orgs/{owner}/repos?limit=100"),
                None => "/user/repos?limit=100".into(),
            },
            ProviderKind::Bitbucket => {
                let workspace = self.namespace(namespace).ok_or_else(|| {
                    SyncError::CredentialStore("Bitbucket requires a workspace name".into())
                })?;
                format!("/repositories/{workspace}?q=is_private=true&pagelen=100")
            }
            _ => {
                return Err(SyncError::CredentialStore(
                    "this remote uses standard Git without a repository API adapter".into(),
                ))
            }
        };
        let initial_url = Url::parse(&format!("{}{path}", self.api_base))
            .map_err(|_| SyncError::Provider("invalid provider API address".into()))?;
        let git_username = self.git_username(&client, &token, Some(deadline))?;
        let mut url = initial_url.clone();
        let mut seen = HashSet::new();
        let mut repositories = Vec::new();
        for page in 1..=1000 {
            if !seen.insert(url.clone()) {
                return Err(SyncError::Provider("provider pagination loop".into()));
            }
            let value = self.send_json(
                client
                    .get(url.clone())
                    .timeout(Self::remaining(deadline)?.min(PROVIDER_REQUEST_TIMEOUT)),
                &token,
            )?;
            let values = if self.kind == ProviderKind::Bitbucket {
                value.get("values").and_then(Value::as_array)
            } else {
                value.as_array()
            }
            .ok_or_else(|| {
                SyncError::Provider("provider returned an invalid repository list".into())
            })?;
            for item in values {
                let explicitly_public = item
                    .get("private")
                    .and_then(Value::as_bool)
                    .or_else(|| item.get("is_private").and_then(Value::as_bool))
                    .or_else(|| match item.get("visibility").and_then(Value::as_str) {
                        Some("private") => Some(true),
                        Some("public" | "internal") => Some(false),
                        _ => None,
                    })
                    == Some(false);
                if explicitly_public {
                    continue;
                }
                let repo = self.repo_choice(item, git_username.as_deref())?;
                if repo.private {
                    repositories.push(repo);
                }
            }
            if self.kind == ProviderKind::Bitbucket {
                match value.get("next") {
                    None => return Ok(repositories),
                    Some(Value::String(next)) => {
                        url = Self::pagination_url(&initial_url, next)?;
                    }
                    _ => {
                        return Err(SyncError::Provider(
                            "provider returned an invalid pagination link".into(),
                        ))
                    }
                }
            } else if values.is_empty() {
                return Ok(repositories);
            } else {
                url = initial_url.clone();
                url.query_pairs_mut()
                    .append_pair("page", &(page + 1).to_string());
            }
        }
        Err(SyncError::Provider(
            "provider pagination limit exceeded".into(),
        ))
    }
}

impl ProviderAdapter for ApiProvider {
    fn kind(&self) -> ProviderKind {
        self.kind
    }
    fn api_base(&self) -> &str {
        &self.api_base
    }

    fn list_repositories(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
    ) -> Result<Vec<RepositoryChoice>> {
        self.list_repositories_with_timeout(credential_entry, namespace, Duration::from_secs(30))
    }

    fn create_private_repository(
        &self,
        credential_entry: &str,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<RepositoryChoice> {
        if name.trim().is_empty() {
            return Err(SyncError::Provider(
                "repository name cannot be empty".into(),
            ));
        }
        let (client, token) = self.client(credential_entry)?;
        let (path, body) = match self.kind {
            ProviderKind::Github => match self.namespace(namespace) {
                Some(owner) => (
                    format!("/orgs/{owner}/repos"),
                    json!({"name": name, "private": true}),
                ),
                None => ("/user/repos".into(), json!({"name": name, "private": true})),
            },
            ProviderKind::Gitee => match self.namespace(namespace) {
                Some(owner) => (
                    format!("/orgs/{owner}/repos"),
                    json!({"name": name, "private": true}),
                ),
                None => ("/user/repos".into(), json!({"name": name, "private": true})),
            },
            ProviderKind::Gitlab => {
                let namespace_id = self
                    .namespace(namespace)
                    .map(|namespace| self.gitlab_namespace_id(&client, &token, &namespace, None))
                    .transpose()?;
                let mut body = json!({"name": name, "visibility": "private"});
                if let Some(namespace_id) = namespace_id {
                    body["namespace_id"] = json!(namespace_id);
                }
                ("/projects".into(), body)
            }
            ProviderKind::Gitea | ProviderKind::Forgejo => match self.namespace(namespace) {
                Some(owner) => (
                    format!("/orgs/{owner}/repos"),
                    json!({"name": name, "private": true}),
                ),
                None => ("/user/repos".into(), json!({"name": name, "private": true})),
            },
            ProviderKind::Bitbucket => {
                let workspace = self.namespace(namespace).ok_or_else(|| {
                    SyncError::Provider("Bitbucket requires a workspace name".into())
                })?;
                (
                    format!("/repositories/{workspace}/{name}"),
                    json!({"scm": "git", "is_private": true}),
                )
            }
            _ => {
                return Err(SyncError::Provider(
                    "this remote uses standard Git without a repository API adapter".into(),
                ))
            }
        };
        let git_username = self.git_username(&client, &token, None)?;
        let created = self.send_json(
            client.post(format!("{}{path}", self.api_base)).json(&body),
            &token,
        )?;
        let repository = self.repo_choice(&created, git_username.as_deref())?;
        if !repository.private {
            return Err(SyncError::Provider(
                "provider did not confirm that the repository is private".into(),
            ));
        }
        Ok(repository)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn provider_keeps_username_separate_from_clone_url() {
        let provider =
            ApiProvider::hosted(ProviderKind::Github, Arc::new(TestCredentials)).unwrap();
        let item = serde_json::json!({"name":"repo", "clone_url":"https://example.test/repo", "private":true});
        let choice = provider.repo_choice(&item, None).unwrap();
        assert_eq!(choice.clone_url, "https://example.test/repo");
        assert_eq!(choice.git_username.as_deref(), Some("x-access-token"));
    }

    #[derive(Debug)]
    struct TestCredentials;

    impl CredentialProvider for TestCredentials {
        fn get(&self, _: &str) -> Result<String> {
            Ok("test-token".into())
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            unreachable!()
        }
        fn delete(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }

    fn serve_pages(pages: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for body in pages {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 8192];
                let n = stream.read(&mut buf).unwrap();
                requests.push(
                    String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap()
                        .to_owned(),
                );
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
            requests
        });
        (base, handle)
    }

    #[test]
    fn numbered_pages_are_collected_and_malformed_responses_fail() {
        for kind in [
            ProviderKind::Github,
            ProviderKind::Gitlab,
            ProviderKind::Gitea,
            ProviderKind::Forgejo,
        ] {
            let (base, server) = serve_pages(vec![
                r#"[{"name":"one","clone_url":"https://example.test/one","private":true}]"#,
                r#"[{"name":"two","clone_url":"https://example.test/two","private":true}]"#,
                "[]",
            ]);
            let provider = ApiProvider {
                kind,
                api_base: base,
                workspace: None,
                credentials: Arc::new(TestCredentials),
            };
            let repos = provider.list_repositories("test", None).unwrap();
            assert_eq!(
                repos
                    .iter()
                    .map(|repo| repo.name.as_str())
                    .collect::<Vec<_>>(),
                ["one", "two"]
            );
            let requests = server.join().unwrap();
            assert!(requests[1].contains("page=2"));
            assert!(requests[2].contains("page=3"));
        }
        let (base, server) = serve_pages(vec!["{}"]);
        let provider = ApiProvider {
            kind: ProviderKind::Github,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        assert!(provider.list_repositories("test", None).is_err());
        server.join().unwrap();
    }

    #[test]
    fn incomplete_public_repositories_do_not_block_private_repositories() {
        let (base, server) = serve_pages(vec![
            r#"[{"name":"public","private":false}]"#,
            r#"[{"name":"private","clone_url":"https://example.test/private","private":true}]"#,
            "[]",
        ]);
        let provider = ApiProvider {
            kind: ProviderKind::Github,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        let repos = provider.list_repositories("test", None).unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "private");
        server.join().unwrap();

        let (base, server) = serve_pages(vec![r#"[{"name":"private","private":true}]"#]);
        let provider = ApiProvider {
            kind: ProviderKind::Github,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        assert!(provider.list_repositories("test", None).is_err());
        server.join().unwrap();
    }

    #[test]
    fn gitlab_group_listing_uses_selected_namespace() {
        let (base, server) = serve_pages(vec![
            r#"{"id":77}"#,
            r#"[{"name":"team/subgroup/private","clone_url":"https://example.test/private","visibility":"private"}]"#,
            "[]",
        ]);
        let provider = ApiProvider {
            kind: ProviderKind::Gitlab,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        let repos = provider
            .list_repositories("test", Some("team/subgroup"))
            .unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "team/subgroup/private");
        let requests = server.join().unwrap();
        assert!(requests[0].contains("/groups/team%2Fsubgroup"));
        assert!(requests[1].contains("/groups/77/projects?visibility=private"));
        assert!(requests[1].contains("include_subgroups=true"));
        assert!(requests[1].contains("with_shared=false"));
        assert!(requests[2].contains("page=2"));
    }

    #[test]
    fn repository_listing_deadline_includes_account_and_pages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (second_page_tx, second_page_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut served = 0;
            for body in [r#"{"login":"user"}"#, "[]"] {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(1))
                        }
                        _ => return served,
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut buffer = [0; 8192];
                let Ok(read) = stream.read(&mut buffer) else {
                    return served;
                };
                if served == 0 {
                    // Consume part of the shared listing deadline before the
                    // paginated request starts.
                    std::thread::sleep(Duration::from_secs(2));
                }
                if served == 1 {
                    let request = String::from_utf8_lossy(&buffer[..read])
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned();
                    let _ = second_page_tx.send(request);
                    if release_rx.recv_timeout(Duration::from_secs(4)).is_err() {
                        return served;
                    }
                }
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                served += 1;
            }
            served
        });
        let provider = ApiProvider {
            kind: ProviderKind::Gitee,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        let (result_tx, result_rx) = mpsc::channel();
        let client = std::thread::spawn(move || {
            let _ = result_tx.send(provider.list_repositories_with_timeout(
                "test",
                None,
                Duration::from_secs(5),
            ));
        });
        let second_page_request = second_page_rx.recv_timeout(Duration::from_secs(10));
        let result_before_response = result_rx.recv_timeout(Duration::from_secs(4)).ok();
        let completed_before_response = result_before_response.is_some();
        let _ = release_tx.send(());
        let served = server.join().unwrap();
        let final_result =
            result_before_response.or_else(|| result_rx.recv_timeout(Duration::from_secs(1)).ok());
        client.join().unwrap();

        let request = second_page_request.expect("the second page request was not received");
        assert!(
            request.starts_with("GET /user/repos"),
            "unexpected request: {request}"
        );
        assert!(
            completed_before_response,
            "the client did not time out before the server released the second page"
        );
        assert!(final_result.unwrap().is_err());
        assert_eq!(served, 2);
    }

    #[test]
    fn gitlab_namespace_lookup_respects_repository_listing_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (request_tx, request_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(7);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    _ => return None,
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buffer = [0; 8192];
            let Ok(read) = stream.read(&mut buffer) else {
                return None;
            };
            let request = String::from_utf8_lossy(&buffer[..read]);
            let request_line = request.lines().next().unwrap_or_default().to_owned();
            let _ = request_tx.send(request_line.clone());
            if release_rx.recv_timeout(Duration::from_secs(6)).is_err() {
                return Some(request_line);
            }
            let body = r#"{"id":77}"#;
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            Some(request_line)
        });
        let provider = ApiProvider {
            kind: ProviderKind::Gitlab,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        let (result_tx, result_rx) = mpsc::channel();
        let client = std::thread::spawn(move || {
            let _ = result_tx.send(provider.list_repositories_with_timeout(
                "test",
                Some("team"),
                Duration::from_secs(2),
            ));
        });
        let observed_request = request_rx.recv_timeout(Duration::from_secs(5));
        let result_before_response = result_rx.recv_timeout(Duration::from_secs(5)).ok();
        let completed_before_response = result_before_response.is_some();
        let _ = release_tx.send(());
        let server_request = server.join().unwrap();
        let final_result =
            result_before_response.or_else(|| result_rx.recv_timeout(Duration::from_secs(1)).ok());
        client.join().unwrap();

        let request = observed_request.expect("the GitLab group request was not received");
        assert!(
            completed_before_response,
            "the client did not time out before the server released the group response"
        );
        assert!(final_result.unwrap().is_err());
        assert_eq!(server_request.as_deref(), Some(request.as_str()));
        assert!(
            request.starts_with("GET /groups/"),
            "unexpected request: {request}"
        );
    }

    #[test]
    fn gitee_fetches_account_before_creating_a_repository() {
        let (base, server) = serve_pages(vec![
            r#"{"login":"alice"}"#,
            r#"{"name":"backup","clone_url":"https://example.test/backup.git","private":true}"#,
        ]);
        let provider = ApiProvider {
            kind: ProviderKind::Gitee,
            api_base: base,
            workspace: None,
            credentials: Arc::new(TestCredentials),
        };
        let repository = provider
            .create_private_repository("test", None, "backup")
            .unwrap();
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /user "));
        assert!(requests[1].starts_with("POST /user/repos "));
        assert_eq!(repository.git_username.as_deref(), Some("alice"));
        assert!(!repository.clone_url.contains("alice@"));
    }

    #[test]
    fn pagination_links_stay_on_the_repository_endpoint() {
        let initial =
            Url::parse("https://api.bitbucket.org/2.0/repositories/team?pagelen=100").unwrap();
        assert_eq!(
            ApiProvider::pagination_url(&initial, "?page=2")
                .unwrap()
                .query(),
            Some("page=2")
        );
        for next in [
            "https://evil.test/2.0/repositories/team?page=2",
            "http://api.bitbucket.org/2.0/repositories/team",
            "https://user@api.bitbucket.org/2.0/repositories/team",
            "/2.0/user",
            "?page=2#fragment",
        ] {
            assert!(ApiProvider::pagination_url(&initial, next).is_err());
        }
    }

    #[test]
    fn self_hosted_api_requires_https_without_url_credentials() {
        let credentials = default_credential_provider();
        for url in [
            "http://example.test/api",
            "https://user:password@example.test/api",
            "https://example.test/api?token=value",
            "https://example.test/api#fragment",
        ] {
            assert!(
                ApiProvider::self_hosted(ProviderKind::Gitlab, url, credentials.clone()).is_none()
            );
        }
        assert!(ApiProvider::self_hosted(
            ProviderKind::Gitlab,
            "https://example.test/api/v4",
            credentials
        )
        .is_some());
    }
}
