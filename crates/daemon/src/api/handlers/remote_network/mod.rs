//! Handlers da rede de servidores (`RemoteServer*`, `RemoteRpc`, `RemoteSecretCopy`,
//! `RemoteLink*` e os comandos internos de secret selado). A lógica mora em
//! `features::remote_network`; aqui só a adaptação do `Command` para ela.

pub mod remote_link;
pub mod remote_rpc;
pub mod remote_secret_copy;
pub mod remote_server;
pub mod secret_sealed;

use crate::bootstrap::state::AppState;
use crate::protocol::{Command, Response as RpResponse};

pub async fn dispatch(state: AppState, cmd: Command) -> RpResponse {
    match cmd {
        Command::RemoteServerList => remote_server::list(state),
        Command::RemoteServerSave {
            id,
            name,
            access_key,
            scheme,
        } => remote_server::save(state, id, name, access_key, scheme).await,
        Command::RemoteServerDelete { id } => remote_server::delete(state, id),
        Command::RemoteServerTest { id } => remote_server::test(state, id).await,
        Command::RemoteRpc {
            remote_server_id,
            command,
        } => remote_rpc::handle(state, remote_server_id, *command).await,
        Command::SecretsPublicKey => secret_sealed::public_key(state),
        Command::SecretSealedExport {
            project_id,
            service_id,
            name,
            recipient_public_key,
        } => secret_sealed::export(state, project_id, service_id, name, recipient_public_key).await,
        Command::SecretSealedSet {
            project_id,
            service_id,
            name,
            envelope,
            on_exists,
        } => secret_sealed::set(state, project_id, service_id, name, envelope, on_exists).await,
        Command::RemoteSecretCopy {
            source,
            destination,
            name,
            destination_name,
            generate_if_missing,
            kind,
            on_exists,
        } => {
            remote_secret_copy::handle(
                state,
                source,
                destination,
                name,
                destination_name,
                generate_if_missing,
                kind,
                on_exists,
            )
            .await
        }
        Command::RemoteEnvImportPlan {
            source,
            destination,
        } => remote_secret_copy::env_import_plan(state, source, destination).await,
        Command::RemoteEnvImport {
            source,
            destination,
            variables,
            secrets,
            on_exists,
        } => {
            remote_secret_copy::env_import(
                state,
                source,
                destination,
                variables,
                secrets,
                on_exists,
            )
            .await
        }
        Command::RemoteServiceSecretsCopy {
            remote_server_id,
            remote_service_id,
            project_id,
            on_exists,
        } => {
            remote_secret_copy::service_secrets(
                state,
                remote_server_id,
                remote_service_id,
                project_id,
                on_exists,
            )
            .await
        }
        Command::RemoteLinkPlan {
            service_id,
            remote_server_id,
            remote_project_id,
            remote_service_id,
            endpoint,
            env_prefix,
            env_names,
            secret_name,
        } => {
            remote_link::plan(
                state,
                service_id,
                remote_server_id,
                remote_project_id,
                remote_service_id,
                endpoint,
                env_prefix,
                env_names,
                secret_name,
            )
            .await
        }
        Command::RemoteLinkSet {
            service_id,
            link,
            allow_plain,
        } => remote_link::set(state, service_id, link, allow_plain).await,
        Command::RemoteLinkDelete {
            service_id,
            remote_server_id,
            remote_service_id,
        } => remote_link::delete(state, service_id, remote_server_id, remote_service_id).await,
        _ => RpResponse::err("NotImplemented", "command not yet implemented"),
    }
}

/// `ServiceUpdate` de um cliente que não conhece `remote_links` (o app desktop ou a webui de antes
/// da rede de servidores) não apaga os links gravados: chave ausente no JSON = mantém. Para limpar
/// de propósito, mande `"remote_links": []`. Chamado na borda HTTP e na ferramenta `rpc` do agente.
pub async fn keep_remote_links_if_omitted(
    state: &AppState,
    raw: &serde_json::Value,
    cmd: &mut Command,
) {
    let Command::ServiceUpdate { id, spec } = cmd else {
        return;
    };
    let omitted = raw
        .get("ServiceUpdate")
        .and_then(|update| update.get("spec"))
        .and_then(|spec| spec.as_object())
        .is_some_and(|spec| !spec.contains_key("remote_links"));
    if !omitted {
        return;
    }
    if let Ok(Some(current)) = crate::store::services::get(&state.db, id).await {
        spec.remote_links = current.spec.remote_links;
    }
}

#[cfg(test)]
mod integration_tests;
