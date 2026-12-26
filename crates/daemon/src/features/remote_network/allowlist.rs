//! O que pode atravessar um `RemoteRpc`. É um `match` **exaustivo** (sem `_`): um `Command` novo
//! não compila até alguém decidir se ele pode ser executado num servidor remoto.
//!
//! Entram leitura, criar/alterar/importar serviço, gerar secret e deploy. Ficam **sempre** fora,
//! mesmo numa versão futura mais larga: revelar ou exportar secret, apagar, restaurar, recuperar
//! servidor, chave de recuperação, atualização do daemon, limpeza global, token de registry e os
//! próprios comandos da rede de servidores (nada de remoto do remoto).

use crate::protocol::Command;

/// `Ok` se `command` pode rodar num servidor remoto; senão, por quê.
pub fn check(command: &Command) -> Result<(), &'static str> {
    match command {
        // ── leitura ──
        Command::Ping
        | Command::DaemonStatus
        | Command::ProjectList
        | Command::ServiceList { .. }
        | Command::ServiceGet { .. }
        | Command::ServiceExportPlan { .. }
        | Command::ServiceConnectionInfo { .. }
        | Command::IngressRoutes
        | Command::DeployHistory { .. }
        | Command::RecentDeployments { .. }
        | Command::GetBuildLogs { .. }
        | Command::DeployWithDependenciesPlan { .. }
        | Command::ProjectDeployPlan { .. }
        | Command::SecretList { .. }
        | Command::JobList { .. }
        | Command::DeployEngineStatus
        | Command::GitProviderList
        // A Infra do outro servidor (nomes, produto, estado e a que projetos serve; nenhum valor): a
        // pasta "Infra" da Rede, só leitura.
        | Command::InfraList
        | Command::DependencyGraph
        // O que venceu e o que vai vencer no outro servidor: nenhum endereço de e-mail nem senha.
        | Command::NotificationList { .. }
        | Command::ReminderList
        | Command::SecretsPublicKey => Ok(()),
        // O pacote **sem valores** (só os nomes `${CHAVE}`): é o "Exportar para cá".
        Command::ServiceExport {
            include_values: false,
            ..
        } => Ok(()),
        // ── criar / alterar / importar / deployar ──
        Command::ProjectCreate { .. }
        | Command::ServiceCreate(_)
        | Command::ServiceUpdate { .. }
        | Command::ServiceDescriptionSet { .. }
        | Command::ServiceImport(_)
        | Command::SecretGenerate { .. }
        | Command::DeployStart { .. }
        | Command::DeployWithDependencies { .. }
        | Command::ProjectDeploy { .. } => Ok(()),

        // ── segredos em claro ou para fora ──
        Command::SecretReveal { .. }
        | Command::SecretSealedExport { .. }
        | Command::SecretSealedSet { .. }
        | Command::SecretSet { .. }
        | Command::SecretMove { .. }
        | Command::ServiceExport {
            include_values: true,
            ..
        }
        | Command::InfraDownload
        | Command::RegistryTokenCreate { .. }
        | Command::ReminderPreview { .. }
        | Command::ReminderCalendar { .. }
        | Command::NotificationTemplateList
        | Command::EmailSettingsGet
        | Command::NotificationMarkRead { .. }
        | Command::NotificationMarkAllRead
        | Command::NotificationEmailRetry { .. }
        | Command::ReminderMarkHandled { .. }
        | Command::ReminderCreate { .. }
        | Command::ReminderUpdate { .. }
        | Command::ReminderDelete { .. }
        | Command::NotificationTemplateSave { .. }
        | Command::NotificationTemplateDelete { .. }
        | Command::EmailSettingsSet { .. }
        | Command::EmailSettingsTest { .. }
        | Command::EmailSettingsClear
        | Command::EmailRecipientSave { .. }
        | Command::EmailRecipientDelete { .. }
        | Command::BackupDestinationGet
        | Command::BackupDestinationSet { .. }
        | Command::BackupDestinationTest { .. }
        | Command::RecoveryKeyGenerate { .. }
        | Command::GetWebhookUrl { .. }
        | Command::RegenerateWebhookToken { .. } => {
            Err("comando que expõe ou move segredo não atravessa a rede de servidores")
        }
        // ── destrutivo ──
        Command::ServiceDelete { .. }
        | Command::ProjectDelete { .. }
        | Command::EnvironmentDestroy { .. }
        | Command::SecretDelete { .. }
        | Command::JobDelete { .. }
        | Command::DeployDelete { .. }
        | Command::ServiceDataPlan { .. }
        | Command::ServiceBackupRestore { .. }
        | Command::ServiceBackupDelete { .. }
        | Command::ServerRecoverStart { .. }
        | Command::ServerRecoverStatus
        | Command::ServerRecoverRun
        | Command::ServerRecoverCancel
        | Command::ManagedDatabaseDelete { .. }
        | Command::MigrationRollback { .. }
        | Command::MigrationDiscard { .. }
        | Command::RegistryTagDelete { .. }
        | Command::RegistryRepoDelete { .. }
        | Command::RegistryGc
        | Command::RemoveContainer { .. }
        | Command::RemoveImage { .. }
        | Command::RemoveVolume { .. }
        | Command::RemoveNetwork { .. }
        | Command::PruneContainers
        | Command::PruneVolumes { .. }
        | Command::PruneImages { .. }
        | Command::PruneBuildCache
        | Command::PruneNetworks
        | Command::RuntimeCleanupRunNow
        | Command::StopAllManaged
        | Command::StopContainer { .. }
        | Command::LogsExecutionDelete { .. }
        | Command::StateGitResolve { .. } => {
            Err("ação destrutiva não atravessa a rede de servidores")
        }
        // ── o daemon remoto em si ──
        Command::ApplyUpdate { .. }
        | Command::ApplyAppUpdate
        | Command::UpdateRollback
        | Command::CheckUpdate { .. }
        | Command::UpdateStatus
        | Command::SetDaemonSettings { .. }
        | Command::GetDaemonSettings
        | Command::RuntimeCleanupConfigSet { .. }
        | Command::RuntimeCleanupConfigGet
        | Command::StateGitConfigure { .. }
        | Command::StateGitStatus
        | Command::StateGitSyncNow
        | Command::StateGitResume
        | Command::StateGitDismissRemoval { .. }
        | Command::InfraAudit
        | Command::InfraAuditAllow { .. }
        | Command::RecoveryKeyStatus
        | Command::BackupDestinationClear
        | Command::RegistryStatus
        | Command::RegistryRepoList
        | Command::RegistryTagList { .. }
        | Command::RegistryRetentionSet { .. }
        | Command::RegistryTokenList
        | Command::RegistryTokenRevoke { .. }
        | Command::GitProviderCreate { .. }
        | Command::GitProviderDelete { .. }
        | Command::GitOAuthStart { .. }
        | Command::GitRepoList { .. }
        | Command::GitBranchList { .. }
        | Command::GitRepoRefList
        | Command::GitRepoRefPin { .. }
        | Command::EnvBackupList
        | Command::EnvBackupRestore { .. }
        | Command::IngressReconcile { .. }
        | Command::RouteList
        | Command::RouteSave { .. }
        | Command::RouteDelete { .. }
        | Command::DeployQueuePromote { .. }
        | Command::DeployQueueReorder { .. }
        | Command::DeployQueuePause { .. }
        | Command::RuntimeImages
        | Command::RuntimeVolumes
        | Command::RuntimeNetworks
        | Command::RuntimeContainers
        | Command::VolumeList
        | Command::ComposeInsertExternalVolume { .. }
        | Command::WarmAfterCleanupTargets
        | Command::WarmAfterCleanupChoiceSet { .. }
        | Command::ServiceWarmStatusList
        | Command::ServiceWarm { .. }
        | Command::Snapshot
        | Command::LogsSubscribe { .. }
        | Command::LogsUnsubscribe { .. }
        | Command::MetricsSubscribe { .. }
        | Command::MetricsUnsubscribe { .. } => {
            Err("administrar o daemon remoto não passa pela rede de servidores: use a sessão dele")
        }
        // ── rede de servidores: nada de remoto do remoto ──
        Command::RemoteServerList
        | Command::RemoteServerSave { .. }
        | Command::RemoteServerDelete { .. }
        | Command::RemoteServerTest { .. }
        | Command::RemoteRpc { .. }
        | Command::RemoteSecretCopy { .. }
        | Command::RemoteServiceSecretsCopy { .. }
        | Command::RemoteEnvImportPlan { .. }
        | Command::RemoteEnvImport { .. }
        | Command::RemoteLinkPlan { .. }
        | Command::RemoteLinkSet { .. }
        | Command::RemoteLinkDelete { .. } => {
            Err("os comandos da rede de servidores não são encadeados de um remoto para outro")
        }
        // ── fora da primeira entrega ──
        Command::ProjectUpdate { .. }
        | Command::ProjectServicesReorder { .. }
        | Command::ProjectEnvSet { .. }
        | Command::EnvironmentCreate { .. }
        | Command::EnvironmentList { .. }
        | Command::EnvironmentCompare { .. }
        | Command::EnvironmentPromote { .. }
        | Command::ServicePortSuggestions { .. }
        | Command::ServiceVolumeAttach { .. }
        | Command::ServiceVolumeDetach { .. }
        | Command::ServiceStop { .. }
        | Command::ServiceReload { .. }
        | Command::ServiceBackupList { .. }
        | Command::ServiceBackupNow { .. }
        | Command::ServiceBackupPolicySet { .. }
        | Command::DeployAbort { .. }
        | Command::DeployRollback { .. }
        | Command::ReleaseList { .. }
        | Command::ReleaseDiff { .. }
        | Command::ReleaseRollback { .. }
        | Command::LogsGet { .. }
        | Command::LogsHistory { .. }
        | Command::LogsExecutions { .. }
        | Command::SharedAccessList { .. }
        | Command::SharedAccessGrant { .. }
        | Command::SharedAccessRevoke { .. }
        | Command::InfraCreate(_)
        | Command::InfraAdoptPlan { .. }
        | Command::InfraAdopt { .. }
        | Command::InfraRelease { .. }
        | Command::InfraProjectEnv { .. }
        | Command::ManagedDatabaseList { .. }
        | Command::ManagedDatabaseListAll
        | Command::ManagedDatabaseCreate(_)
        | Command::ManagedDatabaseUpdate(_)
        | Command::MigrationStart(_)
        | Command::MigrationGet { .. }
        | Command::MigrationList { .. }
        | Command::SecretRename { .. }
        | Command::EnvKeyRename { .. }
        | Command::EnvValueSet { .. }
        | Command::JobCreate { .. }
        | Command::JobUpdate { .. }
        | Command::JobDescriptionSet { .. }
        | Command::JobRename { .. }
        | Command::JobListAll
        | Command::JobRunNow { .. }
        | Command::JobRunCancel { .. }
        | Command::JobRunHistory { .. }
        | Command::GetJobLogs { .. }
        | Command::JobWarmStatus { .. }
        | Command::JobWarm { .. }
        | Command::WizardCatalog { .. }
        | Command::WizardCreate(_) => {
            Err("este comando ainda não passa pela rede de servidores (fora da primeira entrega)")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{SecretKind, SecretOnExists};

    #[test]
    fn leitura_e_deploy_passam() {
        assert!(check(&Command::ProjectList).is_ok());
        assert!(
            check(&Command::ServiceList {
                project_id: "p".into()
            })
            .is_ok()
        );
        assert!(
            check(&Command::SecretGenerate {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
                kind: SecretKind::Hex,
                length: None,
                on_exists: SecretOnExists::Keep,
            })
            .is_ok()
        );
    }

    #[test]
    fn a_lista_da_infra_passa_mas_criar_nela_nao() {
        assert!(check(&Command::InfraList).is_ok());
        assert!(
            check(&Command::InfraRelease {
                service_id: "s".into()
            })
            .is_err()
        );
    }

    #[test]
    fn revelar_exportar_e_apagar_nunca_passam() {
        for command in [
            Command::SecretReveal {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
            },
            Command::SecretSealedExport {
                project_id: "p".into(),
                service_id: None,
                name: "K".into(),
                recipient_public_key: "age1x".into(),
            },
            Command::ProjectDelete { id: "p".into() },
            Command::InfraDownload,
            Command::RemoteServerList,
        ] {
            assert!(check(&command).is_err(), "{command:?}");
        }
    }
}
