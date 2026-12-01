//! Provider-specific repository APIs. Git history and the data format remain
//! owned by the shared libgit2 engine in the parent module.

use crate::{default_credential_provider, CredentialProvider, ProviderKind, Result, SyncError};
use reqwest::{blocking::Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepositoryChoice {
    pub name: String,
    pub clone_url: String,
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
            clone_url: self.git_clone_url(&clone_url, username),
            private,
        })
    }

    fn git_username(&self, client: &Client, token: &str) -> Result<Option<String>> {
        if self.kind != ProviderKind::Gitee {
            return Ok(None);
        }
        let account = self.send_json(client.get(format!("{}/user", self.api_base)), token)?;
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

    fn gitlab_namespace_id(&self, client: &Client, token: &str, namespace: &str) -> Result<u64> {
        let mut url = Url::parse(&format!("{}/", self.api_base))
            .map_err(|_| SyncError::Provider("invalid GitLab API address".into()))?;
        url.path_segments_mut()
            .map_err(|_| SyncError::Provider("invalid GitLab API address".into()))?
            .pop_if_empty()
            .push("groups")
            .push(namespace);
        let group = self.send_json(client.get(url), token)?;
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

    fn git_clone_url(&self, url: &str, account_username: Option<&str>) -> String {
        let username = match self.kind {
            ProviderKind::Github => "x-access-token",
            ProviderKind::Gitee => account_username.unwrap_or("oauth2"),
            ProviderKind::Gitlab => "oauth2",
            ProviderKind::Gitea | ProviderKind::Forgejo => "token",
            ProviderKind::Bitbucket => "x-token-auth",
            _ => return url.to_owned(),
        };
        if let Some(host_and_path) = url.strip_prefix("https://") {
            if host_and_path
                .split('/')
                .next()
                .unwrap_or_default()
                .contains('@')
            {
                url.to_owned()
            } else {
                format!("https://{username}@{host_and_path}")
            }
        } else {
            url.to_owned()
        }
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
            ProviderKind::Gitlab => {
                "/projects?membership=true&visibility=private&per_page=100".into()
            }
            ProviderKind::Gitea | ProviderKind::Forgejo => match self.namespace(namespace) {
                Some(owner) => format!("/orgs/{owner}/repos"),
                None => "/user/repos".into(),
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
        let value = self.send_json(client.get(format!("{}{path}", self.api_base)), &token)?;
        let git_username = self.git_username(&client, &token)?;
        let values = value
            .as_array()
            .or_else(|| value.get("values").and_then(Value::as_array))
            .cloned()
            .unwrap_or_default();
        Ok(values
            .iter()
            .filter_map(|item| self.repo_choice(item, git_username.as_deref()).ok())
            .filter(|repo| repo.private)
            .collect())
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
                    .map(|namespace| self.gitlab_namespace_id(&client, &token, &namespace))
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
        let created = self.send_json(
            client.post(format!("{}{path}", self.api_base)).json(&body),
            &token,
        )?;
        let git_username = self.git_username(&client, &token)?;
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
