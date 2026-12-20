//! `RemoteSecretCopy`: um secret de um servidor para outro **sem o valor passar por cliente
//! nenhum**. Ordem (`docs/plano-rede-entre-servidores.md` §5):
//!
//! 1. o destino diz a sua chave pública `age` (`SecretsPublicKey`);
//! 2. se pedido, a origem sorteia o secret (`SecretGenerate`, `Keep`);
//! 3. a origem decifra internamente e sela **só** para o destino (`SecretSealedExport`);
//! 4. o destino abre com a própria identidade e grava (`SecretSealedSet`);
//! 5. as duas impressões digitais são comparadas.
//!
//! O envelope vive só nesta função: não é gravado, não vai a log e não entra em retry.

use super::client::RemoteClient;
use super::{RemoteError, RemoteNetworkContext, registry};
use crate::domain::{RemoteSecretCopyResult, RemoteSecretLocation, RemoteServer};
use crate::platform::secrets::{GenerateOutcome, Scope};
use crate::protocol::{Command, Response, SecretKind, SecretOnExists};

/// Uma ponta da cópia: este daemon ou um remoto cadastrado.
enum Side {
    Local,
    Remote(Box<RemoteServer>, RemoteClient),
}

impl Side {
    fn open(
        ctx: &RemoteNetworkContext,
        location: &RemoteSecretLocation,
    ) -> Result<Self, RemoteError> {
        match location.remote_id() {
            None => Ok(Side::Local),
            Some(id) => {
                let (server, client) = registry::client_for(ctx, id)?;
                Ok(Side::Remote(Box::new(server), client))
            }
        }
    }

    fn label(&self) -> String {
        match self {
            Side::Local => "este servidor".into(),
            Side::Remote(server, _) => format!("servidor '{}'", server.name),
        }
    }

    async fn call(&self, command: Command) -> Result<Response, RemoteError> {
        let Side::Remote(server, client) = self else {
            unreachable!("call só em ponta remota");
        };
        match client.rpc(&command).await {
            Ok(Response::Err { code, message }) => Err(RemoteError::new_owned(
                code,
                format!("no servidor '{}': {message}", server.name),
            )),
            Ok(response) => Ok(response),
            Err(e) => Err(RemoteError::new(
                e.code(),
                format!("servidor '{}': {}", server.name, e.message()),
            )),
        }
    }
}

fn scope_of(location: &RemoteSecretLocation) -> Scope<'_> {
    match location.service_id.as_deref().filter(|id| !id.is_empty()) {
        Some(service_id) => Scope::Service(service_id),
        None => Scope::Project,
    }
}

fn service_of(location: &RemoteSecretLocation) -> Option<String> {
    location
        .service_id
        .clone()
        .filter(|service_id| !service_id.is_empty())
}

/// Metadados de um valor numa ponta: tamanho e impressão digital.
struct Stamp {
    length: u32,
    fingerprint: String,
}

#[allow(clippy::too_many_arguments)]
pub async fn copy(
    ctx: &RemoteNetworkContext,
    source: RemoteSecretLocation,
    destination: RemoteSecretLocation,
    name: String,
    destination_name: Option<String>,
    generate_if_missing: bool,
    kind: SecretKind,
    on_exists: SecretOnExists,
) -> Result<RemoteSecretCopyResult, RemoteError> {
    let name = name.trim().to_string();
    let destination_name = destination_name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| name.clone());
    if name.is_empty() {
        return Err(RemoteError::new("InvalidName", "informe o nome do secret"));
    }
    if source.remote_id().is_none() && destination.remote_id().is_none() {
        return Err(RemoteError::new(
            "SameServer",
            "origem e destino são este servidor: use mover secret (SecretMove)",
        ));
    }
    if source == destination && name == destination_name {
        return Err(RemoteError::new(
            "SameSecret",
            "origem e destino são o mesmo secret",
        ));
    }
    let source_side = Side::open(ctx, &source)?;
    let destination_side = Side::open(ctx, &destination)?;
    let mut steps: Vec<String> = Vec::new();

    // 1. chave pública do destino (sempre a de agora, não a do cadastro).
    let recipient = match &destination_side {
        Side::Local => ctx.secrets.public_key(),
        Side::Remote(..) => match destination_side.call(Command::SecretsPublicKey).await? {
            Response::SecretsPublicKey { public_key } => public_key,
            _ => {
                return Err(RemoteError::new(
                    "RemoteUnsupported",
                    format!(
                        "{} não informou a chave pública de secrets (versão sem a rede de servidores)",
                        destination_side.label()
                    ),
                ));
            }
        },
    };
    steps.push("public_key".into());

    // 2. sortear na origem, se pedido (Keep: não troca um que já exista).
    let mut generated_at_source = false;
    if generate_if_missing {
        generated_at_source = match &source_side {
            Side::Local => matches!(
                ctx.secrets
                    .generate_scoped(
                        &source.project_id,
                        scope_of(&source),
                        &name,
                        kind,
                        None,
                        SecretOnExists::Keep,
                    )
                    .await
                    .map_err(|e| RemoteError::new("SecretGenerateFailed", e.to_string()))?,
                GenerateOutcome::Created(_)
            ),
            Side::Remote(..) => match source_side
                .call(Command::SecretGenerate {
                    project_id: source.project_id.clone(),
                    service_id: service_of(&source),
                    job_id: None,
                    name: name.clone(),
                    kind,
                    length: None,
                    on_exists: SecretOnExists::Keep,
                })
                .await?
            {
                Response::SecretGenerated { created, .. } => created,
                _ => false,
            },
        };
        if generated_at_source {
            steps.push("generate".into());
        }
    }

    // 3. selar na origem para o destino.
    let (envelope, source_stamp) = match &source_side {
        Side::Local => {
            let (envelope, generated) = ctx
                .secrets
                .seal_for(&source.project_id, scope_of(&source), &name, &recipient)
                .await
                .map_err(|e| RemoteError::new("SecretSealFailed", e.to_string()))?;
            (
                envelope,
                Stamp {
                    length: generated.length,
                    fingerprint: generated.fingerprint,
                },
            )
        }
        Side::Remote(..) => match source_side
            .call(Command::SecretSealedExport {
                project_id: source.project_id.clone(),
                service_id: service_of(&source),
                name: name.clone(),
                recipient_public_key: recipient.clone(),
            })
            .await?
        {
            Response::SecretSealed {
                envelope,
                length,
                fingerprint,
                ..
            } => (
                envelope,
                Stamp {
                    length,
                    fingerprint,
                },
            ),
            _ => {
                return Err(RemoteError::new(
                    "RemoteProtocolError",
                    "a origem não devolveu um envelope",
                ));
            }
        },
    };
    steps.push("seal".into());

    // 4. gravar no destino.
    let (created, destination_stamp) = match &destination_side {
        Side::Local => {
            let (created, generated) = ctx
                .secrets
                .store_sealed(
                    &destination.project_id,
                    scope_of(&destination),
                    &destination_name,
                    &envelope,
                    on_exists,
                )
                .await
                .map_err(|e| RemoteError::new("SecretStoreFailed", e.to_string()))?;
            (
                created,
                Stamp {
                    length: generated.length,
                    fingerprint: generated.fingerprint,
                },
            )
        }
        Side::Remote(..) => match destination_side
            .call(Command::SecretSealedSet {
                project_id: destination.project_id.clone(),
                service_id: service_of(&destination),
                name: destination_name.clone(),
                envelope,
                on_exists,
            })
            .await?
        {
            Response::SecretGenerated {
                created,
                length,
                fingerprint,
                ..
            } => (
                created,
                Stamp {
                    length,
                    fingerprint,
                },
            ),
            _ => {
                return Err(RemoteError::new(
                    "RemoteProtocolError",
                    "o destino não confirmou a gravação",
                ));
            }
        },
    };
    steps.push("store".into());

    // 5. conferir.
    if source_stamp.fingerprint != destination_stamp.fingerprint {
        return Err(RemoteError::new(
            "FingerprintMismatch",
            format!(
                "as impressões digitais não conferem ({} na origem, {} no destino)",
                source_stamp.fingerprint, destination_stamp.fingerprint
            ),
        ));
    }
    steps.push("verify".into());
    tracing::info!(
        target: "audit",
        from = %source_side.label(),
        to = %destination_side.label(),
        secret = %destination_name,
        fingerprint = %destination_stamp.fingerprint,
        "secret copiado entre servidores"
    );
    Ok(RemoteSecretCopyResult {
        name: destination_name,
        generated_at_source,
        created,
        length: source_stamp.length,
        fingerprint: destination_stamp.fingerprint,
        steps,
    })
}
