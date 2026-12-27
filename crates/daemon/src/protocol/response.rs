//! `Response`: a resposta a cada `Command`.

use crate::domain::*;
use serde::{Deserialize, Serialize};

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Response {
    Ok,
    Project(Box<Project>),
    Projects(Vec<Project>),
    Service(Box<Service>),
    Services(Vec<Service>),
    Deployment(Box<Deployment>),
    Deployments(Vec<Deployment>),
    /// Resposta de `VolumeList`.
    Volumes(Vec<VolumeInfo>),
    /// Resposta de `ComposeInsertExternalVolume`: o texto novo do Compose e a chave a montar.
    ComposeWithVolume {
        content: String,
        key: String,
    },
    /// Resposta de `RouteList`.
    Routes(Vec<Route>),
    /// Resposta de `RouteSave`.
    Route(Box<Route>),
    /// Resposta de `EnvironmentList`.
    Environments(Vec<EnvironmentSummary>),
    /// Resposta de `EnvironmentCompare`.
    EnvironmentComparison(Box<EnvironmentComparison>),
    /// Resposta de `ReleaseList`.
    Releases(Vec<Release>),
    /// Resposta de `ReleaseDiff`.
    ReleaseDiff(Box<ReleaseDiff>),
    /// Resposta de `DeployWithDependencies` e `ProjectDeploy`: o plano, na ordem em que entrou na fila.
    DeployBatch(Vec<DeployBatchItem>),
    Logs(Vec<LogEntry>),
    /// Resposta de `LogsHistory`. `next_before` = timestamp para pedir a página anterior; `None`
    /// quando não há mais nada para trás.
    LogsHistory {
        entries: Vec<LogHistoryEntry>,
        next_before: Option<chrono::DateTime<chrono::Utc>>,
    },
    /// Resposta de `LogsExecutions`: da mais nova para a mais velha.
    LogsExecutions(Vec<LogExecution>),
    /// Resposta de `LogsExecutionDelete`.
    LogsExecutionsDeleted {
        deleted: u32,
        freed_bytes: u64,
    },
    BuildLogs(Vec<BuildLogLine>),
    DeploymentSummaries(Vec<DeploymentSummary>),
    DaemonStatus(DaemonStatus),
    UpdateInfo(Box<UpdateInfo>),
    UpdateProgress(Box<UpdateProgress>),
    /// `ApplyAppUpdate`: o app desktop desta máquina foi de `from` para `to` (versões do pacote).
    AppUpdated {
        from: String,
        to: String,
    },
    DeployEngineStatus(Box<DeployEngineSummary>),
    Pong {
        uptime_secs: u64,
    },
    WebhookUrl(Option<String>),
    SharedAccessList(Vec<SharedAccess>),
    Infra(Vec<crate::domain::InfraItem>),
    /// Resposta de `DependencyGraph`.
    DependencyGraph(Box<crate::domain::DependencyGraph>),
    InfraAdoptPlan(crate::domain::InfraAdoptPlan),
    InfraDeliveredEnv(Vec<crate::domain::InfraDeliveredEnv>),
    Migration(Box<Migration>),
    Migrations(Vec<Migration>),
    ManagedDatabases(Vec<ManagedDatabase>),
    ConnectionInfo {
        /// Hostname que resolve na rede do projeto (chave do YAML, alias ou,
        /// sem certeza, o nome do container).
        host: String,
        /// URI pronta (`postgresql://user:senha@host:5432/db`).
        internal_url: String,
    },
    DaemonSettings {
        /// URL pública da API, **derivada** de `[api] domain`/`port` — base das
        /// URLs de webhook e do callback OAuth. Só-leitura: não existe setter,
        /// muda-se editando a config do daemon.
        public_base_url: String,
        acme_email: Option<String>,
        registry_domain: Option<String>,
        /// `https://<domínio da API>/mcp`: o endereço para os conectores do claude.ai (web e celular),
        /// que só aceitam a 443. `None` = não publicado (falta domínio, token ou exposição, ou está
        /// desligado em `[api] mcp_on_https`).
        #[serde(default)]
        mcp_https_url: Option<String>,
    },
    SecretNames(Vec<String>),
    /// Resposta de `Command::SecretGenerate`: **nunca** o valor. `created: false` = já existia e foi
    /// mantido (`on_exists: Keep`). `fingerprint` = 8 primeiros hex do SHA-256 do valor guardado,
    /// para conferir "é o mesmo valor?" sem revelá-lo.
    SecretGenerated {
        name: String,
        created: bool,
        length: u32,
        fingerprint: String,
    },
    /// Resposta de `RemoteServerList`.
    RemoteServers(Vec<RemoteServer>),
    /// Resposta de `RemoteServerSave` e `RemoteServerTest`.
    RemoteServer(Box<RemoteServer>),
    /// Resposta de `SecretsPublicKey`.
    SecretsPublicKey {
        public_key: String,
    },
    /// Resposta de `SecretSealedExport`: o envelope, que só o destino abre.
    SecretSealed {
        name: String,
        envelope: String,
        length: u32,
        fingerprint: String,
    },
    /// Resposta de `RemoteSecretCopy`.
    RemoteSecretCopied(RemoteSecretCopyResult),
    /// Resposta de `RemoteServiceSecretsCopy`: um item por secret que o serviço remoto usa.
    RemoteServiceSecretsCopied(Vec<RemoteServiceSecretCopy>),
    /// Prévia do `RemoteEnvImportPlan`.
    RemoteEnvImportPlan(RemoteEnvImportPlan),
    /// Resultado do `RemoteEnvImport`, um item por variável e por secret pedido.
    RemoteEnvImported(Vec<RemoteEnvImportItem>),
    /// Resposta de `RemoteLinkPlan`.
    RemoteLinkPlan(Box<RemoteLinkPlan>),
    /// Situação da sincronização do estado com o git.
    StateGit(Box<StateGitStatus>),
    /// Resposta de `Command::InfraAudit`: onde há valor em claro (sem o valor).
    InfraAudit(Vec<PlaintextFinding>),
    /// Resposta de `Command::InfraDownload`: os arquivos da infra, na ordem estável.
    InfraFiles(Vec<InfraFile>),
    /// O valor de um secret, em resposta a `Command::SecretReveal`. Nunca vai em lista nem em snapshot.
    SecretValue(String),
    /// Resposta de `ServiceExportPlan`.
    ServiceExportPlan(ServiceExportPlan),
    /// Resposta de `ServiceExport`: o pacote e um nome de arquivo sugerido.
    ServiceBundleYaml {
        yaml: String,
        filename: String,
    },
    /// Resposta de `ServiceDataPlan`.
    ServiceDataPlan(ServiceDataPlan),
    /// Resposta de `ServicePortSuggestions`: das mais prováveis para as menos (internas no fim).
    ServicePortSuggestions(Vec<PortSuggestion>),
    /// Resposta de `BackupDestinationGet` e `BackupDestinationSet`.
    BackupDestination(BackupDestinationView),
    /// Resposta de `NotificationList`.
    Notifications(Vec<Notification>),
    /// Resposta de `ReminderList`.
    Reminders(Vec<ReminderView>),
    /// Resposta de `ReminderCreate`, `ReminderUpdate` e `ReminderMarkHandled`.
    Reminder(Box<ReminderView>),
    /// Resposta de `ReminderPreview`.
    ReminderPreview(Box<ReminderPreview>),
    /// Resposta de `ReminderCalendar`: o arquivo pronto para salvar.
    ReminderCalendar {
        filename: String,
        content: String,
    },
    /// Resposta de `NotificationTemplateList`.
    NotificationTemplates(Vec<NotificationTemplate>),
    /// Resposta de `NotificationTemplateSave`.
    NotificationTemplate(NotificationTemplate),
    /// Resposta de `EmailSettingsGet`, `EmailSettingsSet` e `EmailSettingsClear`.
    EmailSettings(Box<EmailSettingsView>),
    /// Resposta de `EmailRecipientSave`.
    EmailRecipient(EmailRecipient),
    /// Resposta de `ServiceBackupList`.
    ServiceBackups(ServiceBackups),
    /// Resposta dos comandos `ServerRecover*`.
    ServerRecover(Box<ServerRecoverInfo>),
    /// Resposta de `ServiceImport` (inclusive o `dry_run`).
    ServiceImportReport(Box<ServiceImportReport>),

    // Git providers
    GitProviders(Vec<GitProvider>),
    GitProviderInfo(Box<GitProvider>),
    /// Authorization URL the client should open (resposta de `GitOAuthStart`).
    OAuthUrl(String),
    GitRepos(Vec<GitRepo>),
    GitBranches(Vec<GitBranch>),
    GitRepoRefs(Vec<GitRepoRef>),
    GitRepoPins(Vec<GitRepoPinResult>),

    PruneResult {
        count: u32,
        reclaimed_bytes: u64,
    },
    /// Resposta de `RuntimeCleanupConfigGet`/`Set` — `last_run` é `None`
    /// enquanto a limpeza automática nunca rodou.
    RuntimeCleanupConfig {
        config: RuntimeCleanupConfig,
        last_run: Option<RuntimeCleanupLastRun>,
    },
    EnvBackupSnapshots(Vec<String>),

    // Docker inventory
    RuntimeImages(Vec<RuntimeImageInfo>),
    RuntimeVolumes(Vec<RuntimeVolumeInfo>),
    RuntimeNetworks(Vec<RuntimeNetworkInfo>),
    /// Todo container do host (rodando + parado), resposta de `RuntimeContainers`.
    RuntimeContainers(Vec<RuntimeContainerInfo>),
    /// Count of rustploy-managed containers stopped (resposta de `StopAllManaged`).
    StopAllResult {
        count: u32,
    },

    /// Tabela de rotas viva do ingress (resposta de `IngressRoutes` e de
    /// `IngressReconcile` — o reconcile devolve a tabela já recalculada).
    IngressRoutes(IngressSnapshot),

    /// Catálogos do wizard, prontos como JSON para o contexto (`new_service_databases`,
    /// `new_service_brokers`, `new_service_templates`). Resposta de `WizardCatalog`.
    WizardCatalog {
        dbs: String,
        brokers: String,
        /// RustFS e MinIO (passo "Storage"). `default`: um daemon antigo não manda o campo.
        #[serde(default)]
        storages: String,
        templates: String,
    },

    /// Snapshot do dashboard como JSON (resposta de `Snapshot`).
    Snapshot(String),

    // Jobs
    Job(Box<Job>),
    Jobs(Vec<Job>),
    JobSummaries(Vec<JobSummary>),
    JobRun(JobRun),
    JobRuns(Vec<JobRun>),
    /// Log de uma execução (resposta de `GetJobLogs`) — reaproveita
    /// `BuildLogLine`, mesma forma de linha (stream + texto + timestamp).
    JobLogs(Vec<BuildLogLine>),
    /// Resposta de `JobWarmStatus`.
    JobWarmStatus(JobWarmStatus),
    /// Resposta de `JobWarm`: `already_warm` = nada foi disparado porque o job
    /// já estava quente.
    JobWarmRequested {
        already_warm: bool,
    },
    /// Resposta de `WarmAfterCleanupTargets` e `WarmAfterCleanupChoiceSet`.
    WarmAfterCleanupTargets(WarmAfterCleanupTargets),
    /// Resposta de `ServiceWarmStatusList`.
    ServiceWarmStatuses(Vec<ServiceWarmStatus>),
    /// Resposta de `ServiceWarm`: `already_warm` = nada foi disparado porque o
    /// serviço já estava quente.
    ServiceWarmRequested {
        already_warm: bool,
    },

    // Registry OCI embutido
    RegistryStatus(RegistryStatusInfo),
    RegistryRepos(Vec<RegistryRepoInfo>),
    RegistryTags(Vec<RegistryTagInfo>),
    /// Resultado do `RegistryGc`: arquivos removidos do CAS/uploads e bytes
    /// liberados no disco.
    RegistryGcResult {
        blobs_removed: u64,
        bytes_freed: u64,
    },
    /// Resposta de `RegistryTokenCreate` — `secret` só aparece aqui, uma vez.
    RegistryTokenCreated {
        name: String,
        secret: String,
    },
    RegistryTokens(Vec<RegistryTokenInfo>),
    /// Resposta de `RecoveryKeyStatus`: há chave de recuperação e qual é a pública (`age1…`).
    RecoveryKey {
        configured: bool,
        public_key: Option<String>,
    },
    /// Resposta de `RecoveryKeyGenerate` — `private_key` (`AGE-SECRET-KEY-1…`) só aparece aqui, uma vez.
    /// `file_base64` é o arquivo de recuperação pronto para salvar e `suggested_filename` o nome
    /// sugerido, para os clientes baixarem sem remontar nada.
    RecoveryKeyGenerated {
        public_key: String,
        private_key: String,
        /// O arquivo de recuperação (`.rpkit`, binário) em base64: o cliente decodifica e grava os bytes.
        file_base64: String,
        suggested_filename: String,
        /// Aviso para mostrar junto (ex.: token OAuth, que pode expirar antes do desastre).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },

    Err {
        code: String,
        message: String,
    },
}

impl Response {
    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Err {
            code: code.into(),
            message: message.into(),
        }
    }
}
