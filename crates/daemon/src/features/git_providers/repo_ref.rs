//! Referência forte a um repositório: o **ID** no provedor, e não o nome.
//!
//! O nome muda num rename, e o nome antigo pode passar a ser de **outro** repositório. `git clone` só
//! aceita endereço, então o ID é a identidade e a URL é derivada dele: antes de cada clone o daemon
//! pergunta ao provedor onde o repositório de ID X está agora ([`resolve_for_clone`]).
//! Ver `docs/plano-referencia-de-repo-por-id.md` no agregador.

use super::{credential_matches_url, https_authority, kind_of, provider_authority};
use crate::domain::{
    GitProviderKind, GitRepo, GitRepoPin, GitRepoRef, GitRepoRefHealth, GitRepoRefStatus,
    ServiceSource,
};
use crate::platform::secrets::SecretsManager;
use crate::store::Db;
use crate::store::git_providers::{self, StoredProvider};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::time::Duration;
use tracing::{info, warn};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Quem guarda a referência.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RepoOwner {
    Service(String),
    Job(String),
}

/// O que se sabe da origem Git na hora de resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOrigin {
    pub url: String,
    pub repo_id: Option<String>,
    pub provider_id: Option<String>,
    pub credentials: Option<String>,
    pub project_id: String,
}

impl RepoOrigin {
    pub fn of_service(source: &crate::domain::GitSource, project_id: &str) -> Self {
        Self {
            url: source.url.clone(),
            repo_id: source.repo_id.clone(),
            provider_id: source.provider_id.clone(),
            credentials: source.credentials.clone(),
            project_id: project_id.to_string(),
        }
    }

    pub fn of_job(source: &crate::domain::JobGitSource, project_id: &str) -> Self {
        Self {
            url: source.url.clone(),
            repo_id: source.repo_id.clone(),
            provider_id: source.provider_id.clone(),
            credentials: source.credentials.clone(),
            project_id: project_id.to_string(),
        }
    }
}

/// A URL a clonar agora e, se houver, o que contar no log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedUrl {
    pub url: String,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    id: String,
    full_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Lookup {
    Found(Found),
    NotFound,
    /// O provedor recusou a credencial (token OAuth vencido, por exemplo).
    Unauthorized,
    /// Rede, 5xx, limite de consultas: não diz nada sobre o repositório.
    Unavailable(String),
}

/// A API do provedor que hospeda uma URL, com a credencial da própria origem (ou anônima).
struct RepoApi {
    kind: GitProviderKind,
    api_base: String,
    token: Option<String>,
}

impl RepoApi {
    async fn by_id(&self, id: &str) -> Lookup {
        // O ID vem do spec (editável por quem usa a API): só dígitos entram no caminho.
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Lookup::Unavailable(format!("ID de repositório inválido: {id:?}"));
        }
        self.get(&format!("{}/repositories/{id}", self.api_base))
            .await
    }

    async fn by_name(&self, full_name: &str) -> Lookup {
        self.get(&format!("{}/repos/{full_name}", self.api_base))
            .await
    }

    async fn get(&self, url: &str) -> Lookup {
        let client = match reqwest::Client::builder()
            .user_agent("rustploy")
            .timeout(LOOKUP_TIMEOUT)
            .build()
        {
            Ok(client) => client,
            Err(e) => return Lookup::Unavailable(e.to_string()),
        };
        let mut request = client.get(url).header("Accept", "application/json");
        if let Some(token) = &self.token {
            let scheme = match self.kind {
                GitProviderKind::Gitea => "token",
                GitProviderKind::Github => "Bearer",
            };
            request = request.header("Authorization", format!("{scheme} {token}"));
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(e) => return Lookup::Unavailable(format!("sem resposta do provedor: {e}")),
        };
        match response.status().as_u16() {
            200 => {}
            401 => return Lookup::Unauthorized,
            404 => return Lookup::NotFound,
            // O GitHub responde 403 (ou 429) quando a cota acaba; sem conta são 60 consultas por hora.
            403 | 429 if quota_is_over(&response) => {
                return Lookup::Unavailable(if self.token.is_some() {
                    "limite de consultas do provedor atingido; tente de novo mais tarde".into()
                } else {
                    "limite de consultas sem conta do provedor atingido; tente de novo em até uma hora, \
                     ou ligue o serviço a uma conta Git"
                        .into()
                });
            }
            status => return Lookup::Unavailable(format!("o provedor respondeu HTTP {status}")),
        }
        #[derive(serde::Deserialize)]
        struct Body {
            id: u64,
            full_name: String,
        }
        match response.json::<Body>().await {
            // O nome vai parar numa URL de clone: só aceita `dono/nome` bem formado.
            Ok(body) if is_full_name(&body.full_name) => Lookup::Found(Found {
                id: body.id.to_string(),
                full_name: body.full_name,
            }),
            Ok(body) => Lookup::Unavailable(format!(
                "nome de repositório inesperado: {:?}",
                body.full_name
            )),
            Err(e) => Lookup::Unavailable(format!("resposta do provedor ilegível: {e}")),
        }
    }
}

fn quota_is_over(response: &reqwest::Response) -> bool {
    response.status().as_u16() == 429
        || response
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|left| left.as_bytes() == b"0")
}

fn is_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_full_name(name: &str) -> bool {
    name.split_once('/')
        .is_some_and(|(owner, repo)| is_segment(owner) && is_segment(repo))
}

/// `dono/nome` de uma URL `https://`: os dois últimos segmentos (um Gitea pode viver num subcaminho).
fn full_name_of(url: &str) -> Option<String> {
    let (_, name, _) = split_url(url)?;
    Some(name)
}

/// `(prefixo até a última barra antes do dono, dono/nome, sufixo)`.
fn split_url(url: &str) -> Option<(String, String, &'static str)> {
    let url = url.trim();
    https_authority(url)?;
    let clean = url.trim_end_matches('/');
    let (clean, suffix) = match clean.strip_suffix(".git") {
        Some(rest) => (rest, ".git"),
        None => (clean, ""),
    };
    let (rest, repo) = clean.rsplit_once('/')?;
    let (prefix, owner) = rest.rsplit_once('/')?;
    // Sem isto, `https://host/repo` daria `host` como dono.
    if !prefix.starts_with("https://") || prefix.len() <= "https://".len() {
        return None;
    }
    let name = format!("{owner}/{repo}");
    is_full_name(&name).then(|| (format!("{prefix}/"), name, suffix))
}

/// A mesma URL com o nome atual. Só `dono/nome` muda: host, porta e subcaminho continuam os gravados,
/// então a resposta da API nunca leva a credencial a outro servidor.
fn with_full_name(url: &str, full_name: &str) -> Option<String> {
    let (prefix, _, suffix) = split_url(url)?;
    Some(format!("{prefix}{full_name}{suffix}"))
}

/// A URL a gravar para um repositório que hoje se chama `full_name`: a mesma, se o nome não mudou.
fn current_url(url: &str, full_name: &str) -> String {
    match full_name_of(url) {
        Some(name) if !name.eq_ignore_ascii_case(full_name) => {
            with_full_name(url, full_name).unwrap_or_else(|| url.to_string())
        }
        _ => url.to_string(),
    }
}

/// O que ficou descoberto ao montar a API de uma origem.
struct Access {
    api: RepoApi,
    /// O provider de onde veio o token, para renová-lo num 401.
    provider: Option<StoredProvider>,
}

/// A API que hospeda `origin.url`. `None`: SSH, `file://` ou um host que o daemon não sabe consultar.
async fn access_for(db: &Db, secrets: &SecretsManager, origin: &RepoOrigin) -> Option<Access> {
    let authority = https_authority(&origin.url)?;
    full_name_of(&origin.url)?;

    let own = match &origin.provider_id {
        Some(id) => git_providers::get(db, id).await.ok().flatten(),
        None => None,
    }
    .filter(|p| credential_matches_url(p, &origin.url));
    if let Some(p) = own {
        return Some(Access {
            api: RepoApi {
                kind: kind_of(&p),
                api_base: api_base(kind_of(&p), &p.base_url),
                token: super::usable_token(secrets, &p).ok(),
            },
            provider: Some(p),
        });
    }

    // Sem conta escolhida: o secret da própria origem, se houver (é o mesmo que o clone já usa).
    let token = match (&origin.provider_id, &origin.credentials) {
        (None, Some(name)) => secrets.get_raw(&origin.project_id, name).await.ok(),
        _ => None,
    };
    let (kind, base_url) = if authority == ("github.com".to_string(), 443) {
        (GitProviderKind::Github, String::new())
    } else {
        // Uma conta do mesmo servidor diz que tipo de API ele fala. O token dela NÃO é usado: a origem
        // não a escolheu.
        let same_host = git_providers::list(db)
            .await
            .ok()?
            .into_iter()
            .find(|p| provider_authority(p).as_ref() == Some(&authority))?;
        (kind_of(&same_host), same_host.base_url)
    };
    Some(Access {
        api: RepoApi {
            kind,
            api_base: api_base(kind, &base_url),
            token,
        },
        provider: None,
    })
}

fn api_base(kind: GitProviderKind, base_url: &str) -> String {
    match kind {
        GitProviderKind::Github => super::github::api_base(base_url),
        GitProviderKind::Gitea => format!("{}/api/v1", base_url.trim_end_matches('/')),
    }
}

impl Access {
    /// Renova o token OAuth vencido. `false`: não há o que renovar.
    async fn refresh(&mut self, db: &Db, secrets: &SecretsManager) -> bool {
        let Some(p) = self.provider.take() else {
            return false;
        };
        match super::refresh_access_token(db, secrets, &p).await {
            Some(token) => {
                self.api.token = Some(token);
                true
            }
            None => false,
        }
    }

    async fn by_id(&mut self, db: &Db, secrets: &SecretsManager, id: &str) -> Lookup {
        match self.api.by_id(id).await {
            Lookup::Unauthorized if self.refresh(db, secrets).await => self.api.by_id(id).await,
            other => other,
        }
    }

    async fn by_name(&mut self, db: &Db, secrets: &SecretsManager, name: &str) -> Lookup {
        match self.api.by_name(name).await {
            Lookup::Unauthorized if self.refresh(db, secrets).await => self.api.by_name(name).await,
            other => other,
        }
    }
}

/// O que fazer com um clone, dadas as respostas do provedor. Separado da rede para ser testável.
///
/// `by_name` só é consultado (e só vem preenchido) quando o ID deu 404.
fn decide(url: &str, id: &str, by_id: Lookup, by_name: Option<Lookup>) -> Result<ResolvedUrl> {
    let keep = |notice: Option<String>| {
        Ok(ResolvedUrl {
            url: url.to_string(),
            notice,
        })
    };
    match by_id {
        Lookup::Found(found) => {
            let current = full_name_of(url).unwrap_or_default();
            if current.eq_ignore_ascii_case(&found.full_name) {
                return keep(None);
            }
            match with_full_name(url, &found.full_name) {
                Some(new_url) => Ok(ResolvedUrl {
                    url: new_url,
                    notice: Some(format!(
                        "repositório renomeado: {current} agora é {} (ID {id})",
                        found.full_name
                    )),
                }),
                None => keep(None),
            }
        }
        Lookup::NotFound => {
            if let Some(Lookup::Found(other)) = &by_name
                && other.id != id
            {
                bail!(
                    "{} agora é OUTRO repositório (ID {}, esperado {id}): deploy interrompido para não \
                     publicar o código errado. Confira a conta Git e a URL do repositório.",
                    other.full_name,
                    other.id
                );
            }
            keep(Some(format!(
                "o provedor não encontrou o repositório de ID {id} (apagado, ou a conta não tem acesso); \
                 usando a URL gravada"
            )))
        }
        Lookup::Unauthorized => keep(Some(
            "o provedor recusou a credencial ao conferir o ID do repositório; usando a URL gravada"
                .into(),
        )),
        Lookup::Unavailable(reason) => keep(Some(format!(
            "não consegui conferir o ID do repositório ({reason}); usando a URL gravada"
        ))),
    }
}

/// A URL a clonar. Sem `repo_id`, a gravada, sem consultar nada. Com ele, a do repositório de agora: se
/// foi renomeado, a URL nova é gravada em `owner`. `Err` só quando o nome passou a ser de outro
/// repositório; provedor fora do ar não impede o deploy.
pub async fn resolve_for_clone(
    db: &Db,
    secrets: &SecretsManager,
    owner: &RepoOwner,
    origin: &RepoOrigin,
) -> Result<ResolvedUrl> {
    let unchanged = ResolvedUrl {
        url: origin.url.clone(),
        notice: None,
    };
    let Some(id) = origin.repo_id.as_deref() else {
        return Ok(unchanged);
    };
    let Some(mut access) = access_for(db, secrets, origin).await else {
        return Ok(unchanged);
    };
    let by_id = access.by_id(db, secrets, id).await;
    let by_name = match (&by_id, full_name_of(&origin.url)) {
        (Lookup::NotFound, Some(name)) => Some(access.by_name(db, secrets, &name).await),
        _ => None,
    };
    let resolved = decide(&origin.url, id, by_id, by_name)?;
    if let Some(notice) = &resolved.notice {
        warn!(?owner, repo_id = %id, "{notice}");
    }
    if resolved.url != origin.url
        && let Err(e) =
            crate::store::repo_refs::set(db, owner, &origin.url, &resolved.url, id).await
    {
        // O clone segue pela URL nova; a gravação é tentada de novo no próximo deploy.
        warn!(?owner, error = %e, "não consegui gravar a URL nova do repositório");
    }
    Ok(resolved)
}

/// Grava o ID de uma origem que **acabou de ser escolhida** (serviço/job criado, ou URL trocada). O que
/// já estava gravado sem ID é do `repo_monitor` (caso sem dúvida) ou do `rustploy-cli repos fix`.
pub fn adopt_in_background(
    db: std::sync::Arc<Db>,
    secrets: std::sync::Arc<SecretsManager>,
    owner: RepoOwner,
    origin: RepoOrigin,
) {
    // Os testes não podem consultar o GitHub de verdade.
    if cfg!(test) || origin.repo_id.is_some() {
        return;
    }
    tokio::spawn(async move {
        let Some(mut access) = access_for(&db, &secrets, &origin).await else {
            return;
        };
        let Some(name) = full_name_of(&origin.url) else {
            return;
        };
        match access.by_name(&db, &secrets, &name).await {
            Lookup::Found(found) => {
                match crate::store::repo_refs::set(
                    &db,
                    &owner,
                    &origin.url,
                    &current_url(&origin.url, &found.full_name),
                    &found.id,
                )
                .await
                {
                    Ok(_) => {
                        info!(?owner, repo = %found.full_name, repo_id = %found.id, "repositório referenciado por ID")
                    }
                    Err(e) => warn!(?owner, error = %e, "não consegui gravar o ID do repositório"),
                }
            }
            other => {
                warn!(?owner, resultado = ?other, "repositório ficou só por URL (rode `rustploy-cli repos check`)")
            }
        }
    });
}

/// Todas as origens Git do servidor (serviços e jobs), com o rótulo `projeto/nome`.
pub(super) fn origins(db: &Db) -> Vec<(RepoOwner, String, RepoOrigin)> {
    let state = db.infra().snapshot();
    let mut out = Vec::new();
    for project in &state.projects {
        for service in &project.services {
            if let ServiceSource::Git(git) = &service.spec.source {
                out.push((
                    RepoOwner::Service(service.id.clone()),
                    format!("{}/{}", project.name, service.spec.name),
                    RepoOrigin::of_service(git, &project.id),
                ));
            }
        }
        for job in &project.jobs {
            if let Some(git) = &job.git_source {
                out.push((
                    RepoOwner::Job(job.id.clone()),
                    format!("{}/{}", project.name, job.name),
                    RepoOrigin::of_job(git, &project.id),
                ));
            }
        }
    }
    out
}

/// O que a consulta de uma origem revelou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Inspection {
    pub(super) status: GitRepoRefStatus,
    pub(super) health: GitRepoRefHealth,
    pub(super) found: Option<Found>,
    pub(super) detail: Option<String>,
}

/// A URL gravada já diz `full_name`?
pub(super) fn same_name(url: &str, full_name: &str) -> bool {
    full_name_of(url).is_some_and(|current| current.eq_ignore_ascii_case(full_name))
}

/// Traduz as respostas do provedor. `by_name` só vem preenchido quando o ID deu 404. `conclusive`: a
/// consulta usou a mesma credencial do clone, então uma recusa aqui é uma recusa lá.
fn describe(
    stored: Option<&str>,
    url: &str,
    lookup: Lookup,
    by_name: Option<Lookup>,
    conclusive: bool,
) -> Inspection {
    let refused = if conclusive {
        GitRepoRefHealth::Broken
    } else {
        GitRepoRefHealth::Ok
    };
    let row = |status, health, found, detail| Inspection {
        status,
        health,
        found,
        detail,
    };
    let current = full_name_of(url).unwrap_or_default();
    match lookup {
        Lookup::Found(found) if same_name(url, &found.full_name) => {
            let status = if stored.is_some() {
                GitRepoRefStatus::Pinned
            } else {
                GitRepoRefStatus::Ready
            };
            row(status, GitRepoRefHealth::Ok, Some(found), None)
        }
        Lookup::Found(found) if stored.is_some() => row(
            GitRepoRefStatus::Renamed,
            GitRepoRefHealth::Ok,
            Some(found),
            Some(format!("a URL gravada ainda diz {current}")),
        ),
        // Sem ID anterior não há como provar que o redirecionamento leva ao repositório certo.
        Lookup::Found(found) => row(
            GitRepoRefStatus::Ready,
            GitRepoRefHealth::Attention,
            Some(found),
            Some(format!("renomeado: a URL gravada ainda diz {current}")),
        ),
        Lookup::NotFound => match by_name {
            // `resolve_for_clone` interrompe o deploy neste caso, com qualquer credencial.
            Some(Lookup::Found(other)) if stored != Some(other.id.as_str()) => row(
                GitRepoRefStatus::NotFound,
                GitRepoRefHealth::Broken,
                None,
                Some(format!(
                    "{} agora é OUTRO repositório (ID {})",
                    other.full_name, other.id
                )),
            ),
            _ => row(
                GitRepoRefStatus::NotFound,
                refused,
                None,
                Some("não encontrado: apagado, ou a credencial não tem acesso".into()),
            ),
        },
        Lookup::Unauthorized => row(
            GitRepoRefStatus::Unavailable,
            refused,
            None,
            Some("o provedor recusou a credencial".into()),
        ),
        Lookup::Unavailable(reason) => row(
            GitRepoRefStatus::Unavailable,
            GitRepoRefHealth::Ok,
            None,
            Some(reason),
        ),
    }
}

/// Respostas já obtidas nesta rodada: dez serviços do mesmo repositório custam uma consulta.
/// Chave: API, credencial e ID ou nome.
#[derive(Default)]
pub(super) struct LookupCache(HashMap<(String, Option<String>, String), Lookup>);

impl LookupCache {
    async fn get(
        &mut self,
        db: &Db,
        secrets: &SecretsManager,
        access: &mut Access,
        wanted: Wanted<'_>,
    ) -> Lookup {
        let path = match wanted {
            Wanted::Id(id) => format!("id:{id}"),
            Wanted::Name(name) => format!("name:{}", name.to_lowercase()),
        };
        let key = (access.api.api_base.clone(), access.api.token.clone(), path);
        if let Some(known) = self.0.get(&key) {
            return known.clone();
        }
        let answer = match wanted {
            Wanted::Id(id) => access.by_id(db, secrets, id).await,
            Wanted::Name(name) => access.by_name(db, secrets, name).await,
        };
        self.0.insert(key, answer.clone());
        answer
    }
}

#[derive(Clone, Copy)]
enum Wanted<'a> {
    Id(&'a str),
    Name(&'a str),
}

/// A recusa do provedor vale para o clone? Não quando o clone usa uma credencial que a consulta não
/// manda igual: usuário e senha dentro da URL, ou um secret que num Gitea pode ser a senha.
fn is_conclusive(access: &Access, origin: &RepoOrigin) -> bool {
    access.provider.is_some()
        || (super::without_userinfo(&origin.url) == origin.url
            && (origin.credentials.is_none() || access.api.kind == GitProviderKind::Github))
}

/// Consulta a situação de uma origem. Não grava nada.
pub(super) async fn inspect(
    db: &Db,
    secrets: &SecretsManager,
    origin: &RepoOrigin,
    cache: &mut LookupCache,
) -> Inspection {
    let (Some(mut access), Some(name)) = (
        access_for(db, secrets, origin).await,
        full_name_of(&origin.url),
    ) else {
        return Inspection {
            status: GitRepoRefStatus::UrlOnly,
            health: GitRepoRefHealth::Ok,
            found: None,
            detail: Some("SSH, arquivo local ou servidor sem conta Git conectada".into()),
        };
    };
    let conclusive = is_conclusive(&access, origin);
    let stored = origin.repo_id.as_deref();
    let wanted = stored.map_or(Wanted::Name(&name), Wanted::Id);
    let lookup = cache.get(db, secrets, &mut access, wanted).await;
    let by_name = match (&lookup, stored) {
        (Lookup::NotFound, Some(_)) => Some(
            cache
                .get(db, secrets, &mut access, Wanted::Name(&name))
                .await,
        ),
        _ => None,
    };
    describe(stored, &origin.url, lookup, by_name, conclusive)
}

pub(super) fn to_row(
    owner: &RepoOwner,
    name: String,
    origin: &RepoOrigin,
    seen: Inspection,
) -> GitRepoRef {
    let (is_job, id) = match owner {
        RepoOwner::Service(id) => (false, id.clone()),
        RepoOwner::Job(id) => (true, id.clone()),
    };
    GitRepoRef {
        id,
        is_job,
        name,
        url: super::without_userinfo(&origin.url),
        status: seen.status,
        health: seen.health,
        repo_id: seen
            .found
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| origin.repo_id.clone()),
        full_name: seen.found.map(|f| f.full_name),
        detail: seen.detail,
        checked_at: None,
    }
}

/// A situação de cada origem Git, consultada agora. Não grava nada. Uma por vez de propósito: em
/// paralelo, várias renovariam o mesmo token OAuth ao mesmo tempo.
pub async fn check_all(db: &Db, secrets: &SecretsManager) -> Vec<GitRepoRef> {
    let mut out = Vec::new();
    let mut cache = LookupCache::default();
    for (owner, name, origin) in origins(db) {
        let seen = inspect(db, secrets, &origin, &mut cache).await;
        out.push(to_row(&owner, name, &origin, seen));
    }
    out
}

/// Grava os IDs que a pessoa conferiu. Cada um é consultado **de novo**: se o nome mudou de dono entre a
/// conferência e a gravação, ou a URL do serviço mudou, a linha é recusada.
pub async fn pin_reviewed(
    db: &Db,
    secrets: &SecretsManager,
    pins: &[GitRepoPin],
) -> Vec<(GitRepoPin, Result<()>)> {
    let known = origins(db);
    let mut out = Vec::new();
    for pin in pins {
        out.push((pin.clone(), pin_one(db, secrets, &known, pin).await));
    }
    out
}

async fn pin_one(
    db: &Db,
    secrets: &SecretsManager,
    known: &[(RepoOwner, String, RepoOrigin)],
    pin: &GitRepoPin,
) -> Result<()> {
    let owner = if pin.is_job {
        RepoOwner::Job(pin.id.clone())
    } else {
        RepoOwner::Service(pin.id.clone())
    };
    let Some((_, _, origin)) = known.iter().find(|(o, _, _)| *o == owner) else {
        bail!("não existe mais, ou não usa um repositório Git");
    };
    match origin.repo_id.as_deref() {
        // Já por ID: só falta acompanhar o nome.
        Some(id) if id == pin.repo_id => return update_name(db, secrets, &owner, origin, id).await,
        Some(id) => bail!("já está ligado a outro repositório (ID {id})"),
        None => {}
    }
    let (Some(mut access), Some(name)) = (
        access_for(db, secrets, origin).await,
        full_name_of(&origin.url),
    ) else {
        bail!("este endereço não pode ser referenciado por ID");
    };
    match access.by_name(db, secrets, &name).await {
        Lookup::Found(found) if found.id == pin.repo_id => {
            if !crate::store::repo_refs::set(
                db,
                &owner,
                &origin.url,
                &current_url(&origin.url, &found.full_name),
                &found.id,
            )
            .await?
            {
                bail!("a URL mudou enquanto gravava; confira de novo");
            }
            info!(?owner, repo = %found.full_name, repo_id = %found.id, "repositório referenciado por ID");
            Ok(())
        }
        Lookup::Found(found) => bail!(
            "{name} agora é o ID {}, e o conferido foi {}; confira de novo",
            found.id,
            pin.repo_id
        ),
        Lookup::NotFound => bail!("o provedor não encontrou {name}"),
        Lookup::Unauthorized => bail!("o provedor recusou a credencial"),
        Lookup::Unavailable(reason) => bail!("{reason}"),
    }
}

/// Atualiza a URL gravada de uma origem que já é por ID, se o repositório mudou de nome.
async fn update_name(
    db: &Db,
    secrets: &SecretsManager,
    owner: &RepoOwner,
    origin: &RepoOrigin,
    id: &str,
) -> Result<()> {
    let Some(mut access) = access_for(db, secrets, origin).await else {
        bail!("este endereço não pode ser consultado por ID");
    };
    match access.by_id(db, secrets, id).await {
        Lookup::Found(found) => {
            store_name(db, owner, origin, &found.full_name).await?;
            Ok(())
        }
        Lookup::NotFound => bail!("o provedor não encontrou o repositório de ID {id}"),
        Lookup::Unauthorized => bail!("o provedor recusou a credencial"),
        Lookup::Unavailable(reason) => bail!("{reason}"),
    }
}

/// Grava o nome atual de uma origem por ID. Não faz nada se ela já o tem.
pub(super) async fn store_name(
    db: &Db,
    owner: &RepoOwner,
    origin: &RepoOrigin,
    full_name: &str,
) -> Result<bool> {
    let (Some(id), Some(current)) = (&origin.repo_id, full_name_of(&origin.url)) else {
        return Ok(false);
    };
    if current.eq_ignore_ascii_case(full_name) || !is_full_name(full_name) {
        return Ok(false);
    }
    let Some(new_url) = with_full_name(&origin.url, full_name) else {
        return Ok(false);
    };
    let saved = crate::store::repo_refs::set(db, owner, &origin.url, &new_url, id).await?;
    if saved {
        info!(?owner, de = %current, para = %full_name, "repositório renomeado: URL atualizada");
    }
    Ok(saved)
}

/// O provedor acabou de listar os repositórios da conta: quem já é por ID e mudou de nome tem a URL
/// atualizada. Sem consulta extra: a lista já traz o nome de cada ID.
pub async fn sync_names(db: &Db, provider: &StoredProvider, repos: &[GitRepo]) {
    for (owner, _, origin) in origins(db) {
        if !credential_matches_url(provider, &origin.url) {
            continue;
        }
        if let Some(repo) = repos
            .iter()
            .find(|r| r.id.is_some() && r.id == origin.repo_id)
            && let Err(e) = store_name(db, &owner, &origin, &repo.full_name).await
        {
            warn!(?owner, error = %e, "não consegui atualizar o nome do repositório");
        }
    }
}

/// Alguém leu `full_name` no provedor: confere pelo ID se as origens que usam esse nome continuam nele.
pub async fn sync_named(
    db: &Db,
    secrets: &SecretsManager,
    provider: &StoredProvider,
    full_name: &str,
) {
    for (owner, _, origin) in origins(db) {
        let same = full_name_of(&origin.url).is_some_and(|n| n.eq_ignore_ascii_case(full_name));
        if let Some(id) = origin.repo_id.as_deref()
            && same
            && credential_matches_url(provider, &origin.url)
            && let Err(e) = update_name(db, secrets, &owner, &origin, id).await
        {
            warn!(?owner, error = %e, "não consegui conferir o nome do repositório");
        }
    }
}

/// A URL que chega num salvamento é só um **nome antigo** do repositório já gravado por ID (o formulário
/// foi aberto antes do rename)? Pergunta ao provedor: se o nome leva ao mesmo ID, é. Sem isto, salvar o
/// formulário desfaria a atualização e perderia a referência. Só consulta quando a URL mudou.
pub async fn is_former_address(
    db: &Db,
    secrets: &SecretsManager,
    stored: &RepoOrigin,
    incoming: &RepoOrigin,
) -> bool {
    let Some(id) = stored.repo_id.as_deref() else {
        return false;
    };
    if incoming.url.trim() == stored.url.trim()
        || https_authority(&incoming.url) != https_authority(&stored.url)
    {
        return false;
    }
    let (Some(mut access), Some(name)) = (
        access_for(db, secrets, incoming).await,
        full_name_of(&incoming.url),
    ) else {
        return false;
    };
    // Mesmo nome escrito de outro jeito (sem `.git`, com outra credencial na URL): é uma edição da URL.
    if full_name_of(&stored.url).is_some_and(|n| n.eq_ignore_ascii_case(&name)) {
        return false;
    }
    matches!(access.by_name(db, secrets, &name).await, Lookup::Found(found) if found.id == id)
}

#[cfg(test)]
#[path = "repo_ref_tests.rs"]
mod tests;
