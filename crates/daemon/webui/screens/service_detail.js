// screens/service_detail.js — detalhe de um serviço. Porta de service.gv
// (client iced): as 8 abas (General/Connection/Environment/Domains/
// Deployments/Healthcheck/Logs/Advanced). A edição de origem (Compose /
// Git / conta conectada Gitea-GitHub / Zip) mora na aba General, mesmo
// lugar do iced (ver service.gv ~L192-566) — não é uma aba própria. Estado
// de navegação/fetch/mutação mora no Alpine.store('app') (app.js); este
// módulo só formata para exibição e cuida dos formulários locais (novo env
// var, novo domínio, form de origem).
import {
  withBranch,
  jobSummaryRows,
  serviceStatusLabelKind,
  serviceWarmLabel,
  warmReasonText,
  sourceSummary,
  looksLikeGitUrl,
  dateDayMonthHourMinuteSecond,
  formatDuration,
  stateLabelKind,
  deployStateTerminal,
  dotenvFromVars,
  envValueFromDraft,
  parseDotenv,
  dotenvErrorsMessage,
  confirmEnvKey,
  stripAnsi,
  timeHms,
  safeName,
  internalUrl,
  composeHost,
  externalUrl,
  envRowsWithComments,
  formatBytes,
  tcpRoutes,
} from "../format.js";
import { t } from "../i18n.js";
import { envRowEditor } from "../env_rows.js";
import { specCommandLine, splitCommandLine } from "../command_line.js";

document.addEventListener("alpine:init", () => {
  Alpine.data("serviceDetail", () => ({
    get store() {
      return Alpine.store("app");
    },
    newEnvKey: "",
    newEnvValue: "",
    // "usar secret" no form de adicionar: o valor vem da lista de secrets, não digitado.
    newEnvIsSecret: false,
    // Linha de variável editável no lugar, com OK + confirmação (env_rows.js). Uma variável do
    // serviço enxerga os secrets dele e os do projeto (no deploy, o do serviço vale antes).
    ...envRowEditor({
      scope() {
        return { project_id: this.svc?.spec?.project_id, service_id: this.svc?.id };
      },
      secretOptions() {
        return this.envSecretChoices;
      },
      async afterSave() {
        await this.store.fetchServiceDetail(this.svc.id);
        await this.store.refreshNow();
        await this.loadServiceSecrets();
      },
    }),
    // Secrets DESTE serviço (só os nomes; o valor nunca volta do daemon).
    serviceSecrets: [],
    // Valores de secret que o usuário pediu para ver (SecretReveal), por nome. Só em memória; some ao trocar de serviço.
    revealedSecrets: {},
    revealedFor: null,
    newServiceSecretName: "",
    newServiceSecretValue: "",
    newDomain: "",
    newDomainPort: "",
    newDomainTls: false,
    // Portas TCP do host (docs/arquivo/plano-multiplas-portas-tcp.md). Host vazio = automática.
    newTcpHost: "",
    newTcpContainer: "",
    newTcpLabel: "",
    newTcpTls: false,
    portSuggestions: null,
    buildLogText: "",
    buildLogFor: null,
    timeHms,

    // `x-show` mantém este componente montado por toda a sessão — abrir um
    // serviço não recria o Alpine.data. `initGeneralForm()` roda no clique da
    // aba (mesmo padrão de initHealthcheckForm/initAdvancedForm), mas a aba General é a
    // default de `openService()`, que não passa por nenhum clique — daí o
    // watch, pra sincronizar o form assim que `serviceDetail` chega do fetch.
    init() {
      // Título editável: segue o nome do serviço (exceto durante a edição).
      this.$watch(
        () => (this.svc ? `${this.svc.id}\u0000${this.svc.spec.name}` : ""),
        () => this.syncTitleField()
      );
      this.syncTitleField();
      let detailRef = null; // fora do estado reativo de propósito
      let detailSignature = "";
      this.$watch(
        () => this.store.serviceDetail,
        () => {
          // Mesmo objeto, mudado só o nome ou a descrição (titleSave/descriptionSave):
          // nada mais a recarregar — reiniciar o form da aba General perderia o
          // que está sendo digitado lá.
          // Objeto novo (fetch) sempre recarrega, como antes.
          const detail = this.store.serviceDetail;
          const signature = detail ? JSON.stringify({ ...detail, spec: { ...detail.spec, name: null, description: null } }) : "";
          const rawDetail = detail ? Alpine.raw(detail) : null;
          const sameObject = rawDetail !== null && rawDetail === detailRef;
          detailRef = rawDetail;
          if (sameObject && signature === detailSignature) return;
          detailSignature = signature;
          if (this.store.serviceTab === "general") this.initGeneralForm();
          this.loadDescription();
          this.loadConnectionUrl();
          if (this.revealedFor !== this.svc?.id) {
            this.revealedFor = this.svc?.id ?? null;
            this.revealedSecrets = {};
            this.portSuggestions = null; // as sugestões são do serviço anterior
          }
          this.loadServiceSecrets();
          this.loadSharedState();
          this.loadMigration();
          this.loadWebhook();
        }
      );
    },

    // ── Webhook de deploy (aba Deployments) ────────────────────────────────
    // Porta de handlers/services.luau (set_webhook_url / regen_webhook). Servido
    // pelo MESMO listener da API; Compose não tem webhook. O token nasce no
    // primeiro deploy — antes disso o daemon devolve `WebhookUrl: null`.
    webhookUrl: "",
    webhookBusy: false,
    get webhookSupported() {
      const spec = this.store.serviceDetail && this.store.serviceDetail.spec;
      return !!spec && !(spec.source && spec.source.Compose);
    },
    async loadWebhook() {
      this.webhookUrl = "";
      const serviceId = this.store.selectedServiceId;
      if (!serviceId || !this.webhookSupported) return;
      const getWebhookUrlResponse = await this.store.api.rpc({ GetWebhookUrl: { service_id: serviceId } });
      if (getWebhookUrlResponse.ok && typeof getWebhookUrlResponse.value?.WebhookUrl === "string") this.webhookUrl = getWebhookUrlResponse.value.WebhookUrl;
    },
    async regenWebhook() {
      if (!confirm(t("Regenerar o token do webhook? A URL anterior deixa de funcionar na hora."))) return;
      this.webhookBusy = true;
      const regenerateWebhookTokenResponse = await this.store.api.rpcChecked({ RegenerateWebhookToken: { service_id: this.store.selectedServiceId } });
      this.webhookBusy = false;
      if (regenerateWebhookTokenResponse.ok && typeof regenerateWebhookTokenResponse.value?.WebhookUrl === "string") {
        this.webhookUrl = regenerateWebhookTokenResponse.value.WebhookUrl;
        this.store.toastOk(t("token do webhook regenerado"));
      } else {
        this.store.toastError("erro: " + (regenerateWebhookTokenResponse.error || t("resposta inesperada")));
      }
    },

    // ── Dados do serviço (aba Dados) ─────────────────────────────────────────
    // Exportar/importar os volumes (ou o dump do banco) do serviço. Os bytes vão pelas rotas
    // `/data/export` e `/data/import` (só a chave mestra); o plano é o `ServiceDataPlan`.
    dataPlan: null,
    dataBusy: false,
    dataStop: true,
    dataEncrypt: false,
    dataFile: null,
    dataPreview: null,
    dataResult: null,
    async loadData() {
      this.dataPlan = null;
      this.dataPreview = null;
      this.dataResult = null;
      this.dataFile = null;
      const serviceId = this.store.selectedServiceId;
      if (!serviceId) return;
      const planResponse = await this.store.api.rpcChecked({ ServiceDataPlan: { service_id: serviceId } });
      if (planResponse.ok && planResponse.value?.ServiceDataPlan) {
        this.dataPlan = planResponse.value.ServiceDataPlan;
        this.dataEncrypt = !!this.dataPlan.encrypt_default;
      }
      else this.store.toastError(planResponse.error || t("resposta inesperada do daemon"));
      this.loadBackups(true);
    },
    // ── Backup no S3 (docs/arquivo/plano-backup-de-dados-para-s3.md, Fase 2) ────────
    // O destino é um só por servidor (Settings → Backups). O backup e a restauração rodam em segundo
    // plano no daemon; aqui só se dispara e se acompanha `ServiceBackupList(.last_run)` a cada 3 s.
    backups: null,
    backupTimer: null,
    // Política do backup automático (docs/arquivo/plano-backup-de-dados-para-s3.md, Fase 3). O formulário só é
    // preenchido ao abrir a aba e depois de salvar: o repoll de 3 s não pode apagar o que se digita.
    backupForm: { enabled: false, kind: "daily", hours: 6, time: "03:00", weekday: 0, keep: 7, stop: true },
    backupFormFromPolicy(policy) {
      const form = { enabled: false, kind: "daily", hours: 6, time: "03:00", weekday: 0, keep: 7, stop: true };
      if (policy) {
        form.enabled = !!policy.enabled;
        form.keep = policy.keep ?? 7;
        form.stop = policy.stop !== false;
        const two = (n) => String(n).padStart(2, "0");
        const rec = policy.recurrence || {};
        if (rec.IntervalHours != null) {
          form.kind = "interval";
          form.hours = rec.IntervalHours;
        } else if (rec.Daily) {
          form.kind = "daily";
          form.time = two(rec.Daily.hour) + ":" + two(rec.Daily.minute);
        } else if (rec.Weekly) {
          form.kind = "weekly";
          form.weekday = rec.Weekly.weekday;
          form.time = two(rec.Weekly.hour) + ":" + two(rec.Weekly.minute);
        }
      }
      return form;
    },
    backupPolicyFromForm() {
      const form = this.backupForm;
      const [hour, minute] = String(form.time || "03:00").split(":").map((n) => parseInt(n, 10) || 0);
      let recurrence;
      if (form.kind === "interval") recurrence = { IntervalHours: parseInt(form.hours, 10) || 1 };
      else if (form.kind === "weekly") recurrence = { Weekly: { weekday: parseInt(form.weekday, 10) || 0, hour, minute } };
      else recurrence = { Daily: { hour, minute } };
      return { enabled: !!form.enabled, recurrence, keep: parseInt(form.keep, 10) || 7, stop: !!form.stop };
    },
    async saveBackupPolicy() {
      const policyResponse = await this.store.api.rpcChecked({
        ServiceBackupPolicySet: { service_id: this.store.selectedServiceId, policy: this.backupPolicyFromForm() },
      });
      if (policyResponse.ok && policyResponse.value?.ServiceBackups) {
        this.backups = policyResponse.value.ServiceBackups;
        this.backupForm = this.backupFormFromPolicy(this.backups.policy);
      }
      this.store.toastResult(policyResponse, t("política de backup salva"));
    },
    formatSize(bytes) {
      return formatBytes(bytes || 0);
    },
    get backupRunning() {
      return this.backups?.last_run?.state === "running";
    },
    async loadBackups(fillForm = false) {
      clearTimeout(this.backupTimer);
      const serviceId = this.store.selectedServiceId;
      if (!serviceId) return;
      const listResponse = await this.store.api.rpc({ ServiceBackupList: { service_id: serviceId } });
      if (listResponse.ok && listResponse.value?.ServiceBackups) {
        this.backups = listResponse.value.ServiceBackups;
        if (fillForm) this.backupForm = this.backupFormFromPolicy(this.backups.policy);
      }
      // enquanto roda (e a aba está aberta), repolla
      if (this.backupRunning && this.store.serviceTab === "dados") {
        this.backupTimer = setTimeout(() => this.loadBackups(false), 3000);
      }
    },
    async backupNow() {
      const serviceId = this.store.selectedServiceId;
      const nowResponse = await this.store.api.rpcChecked({ ServiceBackupNow: { service_id: serviceId } });
      if (this.store.toastResult(nowResponse, t("backup iniciado"))) await this.loadBackups();
    },
    async restoreBackup(entry) {
      if (!confirm(t("Isto SUBSTITUI os dados atuais do serviço pelo backup de {0}. Continuar?").replace("{0}", entry.last_modified))) return;
      const restoreResponse = await this.store.api.rpcChecked({
        ServiceBackupRestore: { service_id: this.store.selectedServiceId, key: entry.key, confirm: true },
      });
      if (this.store.toastResult(restoreResponse, t("restauração iniciada"))) await this.loadBackups();
    },
    async deleteBackup(entry) {
      if (!confirm(t("Apagar este backup ({0})? Ação irreversível.").replace("{0}", entry.last_modified))) return;
      const deleteResponse = await this.store.api.rpcChecked({
        ServiceBackupDelete: { service_id: this.store.selectedServiceId, key: entry.key },
      });
      if (this.store.toastResult(deleteResponse, t("backup apagado"))) await this.loadBackups();
    },
    /** Uma linha para a última operação: "backup concluído em … (3,0 MB)" / "falhou: …". */
    get backupRunLabel() {
      const run = this.backups?.last_run;
      if (!run) return "";
      const what = run.op === "restore" ? t("restauração") : t("backup");
      if (run.state === "running") return what + " · " + t("em andamento…");
      if (run.state === "failed") return what + " · " + t("falhou: ") + (run.error || "");
      const size = run.size_bytes != null ? " (" + formatBytes(run.size_bytes) + ")" : "";
      return what + " · " + t("concluído") + " " + (run.finished_at || "") + size;
    },
    get dataIsDatabase() {
      return (this.dataPlan?.parts || []).some((part) => part.kind === "database");
    },
    async exportData() {
      this.dataBusy = true;
      this.dataResult = null;
      const downloadResponse = await this.store.api.downloadServiceData(this.store.selectedServiceId, this.dataStop && !this.dataIsDatabase, this.dataEncrypt);
      this.dataBusy = false;
      if (!downloadResponse.ok) {
        this.store.toastError(downloadResponse.error);
        return;
      }
      const url = URL.createObjectURL(downloadResponse.blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = downloadResponse.filename;
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
      this.store.toastOk(t("pacote de dados baixado"));
    },
    pickDataFile(event) {
      this.dataFile = event.target.files?.[0] || null;
      this.dataPreview = null;
      this.dataResult = null;
    },
    // 1º passo: o daemon confere o pacote e diz o que será substituído (nada muda).
    async previewImportData() {
      if (!this.dataFile) return;
      this.dataBusy = true;
      const previewResponse = await this.store.api.uploadServiceData(this.store.selectedServiceId, this.dataFile, false);
      this.dataBusy = false;
      if (!previewResponse.ok) {
        this.store.toastError(previewResponse.error);
        return;
      }
      this.dataPreview = previewResponse.value;
    },
    // 2º passo: confirmado, envia de novo e aplica.
    async confirmImportData() {
      if (!this.dataFile || !this.dataPreview) return;
      if (!confirm(t("Isto SUBSTITUI os dados atuais do serviço. Continuar?"))) return;
      this.dataBusy = true;
      const importResponse = await this.store.api.uploadServiceData(this.store.selectedServiceId, this.dataFile, true);
      this.dataBusy = false;
      if (!importResponse.ok) {
        this.store.toastError(importResponse.error);
        return;
      }
      this.dataResult = importResponse.value;
      this.dataPreview = null;
      this.store.toastOk(t("dados importados"));
    },

    // ── Migração para banco compartilhado (aba Migrar) ─────────────────────
    // Porta de handlers/services.luau (load_migration_state, mig_*). O daemon
    // roda os passos em segundo plano; enquanto `Running`, repolla a cada 3 s.
    migrationDestinations: [],
    mig: null,
    migrationTimer: null,
    serviceFormMigration: { db: "", dest: "", env: "" },
    get canMigrate() {
      return this.canShare && !this.svc?.spec?.shared;
    },
    get migrationSteps() {
      const icon = { ok: "✓", running: "…", failed: "✗", skipped: "–", pending: "·" };
      return (this.mig?.steps || []).map((step) => ({ ...step, icon: icon[step.state] || "·" }));
    },
    async loadMigration() {
      clearTimeout(this.migrationTimer);
      if (!this.canMigrate) {
        this.mig = null;
        if (this.store.serviceTab === "migrar") this.store.setServiceTab("general");
        return;
      }
      const spec = this.svc.spec;
      const serviceId = this.svc.id;
      if (!this.serviceFormMigration.db) {
        // Serviço primeiro, depois o projeto (mesma precedência do deploy).
        const projectEnv = (this.store.snap?.projects || []).find((project) => project.id === spec.project_id)?.env_vars || [];
        const get = (key) => [spec.env_vars || [], projectEnv].map((envVars) => envVars.find((v) => v.key === key)?.value?.Plain).find(Boolean);
        this.serviceFormMigration.db = get("POSTGRES_DB") || get("MYSQL_DATABASE") || "";
      }
      const [destinationsResponse, migrationsResponse] = await Promise.all([
        this.store.api.rpc("ManagedDatabaseListAll"),
        this.store.api.rpc({ MigrationList: { project_id: spec.project_id } }),
      ]);
      this.migrationDestinations = (destinationsResponse.ok ? destinationsResponse.value?.ManagedDatabases || [] : [])
        .filter((database) => database.project_id === spec.project_id)
        .map((database) => ({ id: database.id, name: `${database.name} (${database.env_var})` }));
      this.mig = (migrationsResponse.ok ? migrationsResponse.value?.Migrations || [] : []).find((migration) => migration.source_service_id === serviceId) || null;
      if (this.mig?.status === "Running") {
        this.migrationTimer = setTimeout(() => this.svc?.id === serviceId && this.loadMigration(), 3000);
      }
    },
    async startMigration() {
      if (!this.serviceFormMigration.dest || !this.serviceFormMigration.db.trim()) {
        this.store.toastError(t("Escolha o database de destino e informe o de origem"));
        return;
      }
      if (!confirm(t("Os serviços do projeto que usam este banco serão parados durante o dump/restore e subirão de novo no banco novo. O banco antigo é mantido (parado) para rollback. Iniciar?"))) return;
      const migrationStartResponse = await this.store.api.rpcChecked({
        MigrationStart: {
          source_service_id: this.svc.id,
          source_database: this.serviceFormMigration.db.trim(),
          dest_database_id: this.serviceFormMigration.dest,
          env_var: this.serviceFormMigration.env.trim(),
        },
      });
      if (!migrationStartResponse.ok) {
        this.store.toastError(migrationStartResponse.error);
        return;
      }
      this.store.toastOk(t("Migração iniciada"));
      await this.loadMigration();
    },
    async rollbackMigration() {
      if (!confirm(t("A app volta ao banco antigo. O que foi escrito no banco novo depois da migração se perde. Reverter?"))) return;
      const migrationRollbackResponse = await this.store.api.rpcChecked({ MigrationRollback: { id: this.mig.id } });
      if (!migrationRollbackResponse.ok) this.store.toastError(migrationRollbackResponse.error);
      await this.loadMigration();
    },
    async discardOldDatabase() {
      if (!confirm(t("O serviço do banco antigo é removido, com os dados dele. Sem volta. Descartar?"))) return;
      const migrationDiscardResponse = await this.store.api.rpcChecked({ MigrationDiscard: { id: this.mig.id } });
      if (!migrationDiscardResponse.ok) {
        this.store.toastError(migrationDiscardResponse.error);
        return;
      }
      this.store.toastOk(t("Banco antigo descartado"));
      this.store.nav("projects");
    },

    // ── Servidor de banco compartilhado (aba Databases) ────────────────────
    // Porta de handlers/services.luau (load_shared_state, mdb_*, shared_*).
    // O daemon cria database + usuário, conecta o servidor à rede do projeto
    // e grava a env var nele — ver docs/arquivo/plano-banco-compartilhado.md.
    mdbs: [],
    sharedDatabaseProjects: [],
    sharedDatabaseUrl: "",
    sharedDatabaseLabel: "",
    serviceFormSharedDatabase: { name: "", project: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false },
    get canShare() {
      const normalizedKind = (this.svc?.spec?.product || "").toLowerCase();
      return (
        ["postgres", "postgresql", "mysql", "mariadb", "mongodb", "mongo"].includes(normalizedKind) &&
        !!this.svc?.spec?.source?.Compose
      );
    },
    get isShared() {
      return this.canShare && !!this.svc?.spec?.shared;
    },
    // O lado de quem usa (os databases do projeto) mora na tela do PROJETO
    // (project_detail.js): o database gerenciado é do projeto.
    sharedDatabaseEdit: { id: "", label: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false },
    get showDatabasesTab() {
      return this.isShared;
    },
    sharedDatabaseRow(database, project) {
      const server = this.allServicesForLinks.find((pair) => pair.svc.id === database.server_service_id);
      return {
        id: database.id,
        name: database.name,
        project,
        server: server ? `${server.svc.spec.name} · ${server.proj}` : database.server_service_id,
        envVar: database.env_var,
        url: database.connection_url,
        limit: database.connection_limit,
        timeout: database.statement_timeout_ms,
      };
    },
    async loadSharedState() {
      if (!this.isShared) {
        this.mdbs = [];
        if (this.store.serviceTab === "databases") this.store.setServiceTab("general");
        return;
      }
      const serviceId = this.svc.id;
      const [projectsResponse, databasesResponse] = await Promise.all([
        this.store.api.rpc("ProjectList"),
        this.store.api.rpc({ ManagedDatabaseList: { server_service_id: serviceId } }),
      ]);
      const projects = projectsResponse.ok ? projectsResponse.value?.Projects || [] : [];
      this.sharedDatabaseProjects = projects.map((project) => ({ id: project.id, name: project.name }));
      const names = Object.fromEntries(projects.map((project) => [project.id, project.name]));
      this.mdbs = (databasesResponse.ok ? databasesResponse.value?.ManagedDatabases || [] : []).map((database) =>
        this.sharedDatabaseRow(database, names[database.project_id] || database.project_id)
      );
    },
    editSharedDatabase(database) {
      const blank = (value) => (value === null || value === undefined ? "" : String(value));
      this.sharedDatabaseEdit = {
        id: database.id,
        label: database.name,
        env: database.envVar,
        limit: blank(database.limit),
        timeout: blank(database.timeout),
        overwrite: false,
        skipEnv: false,
      };
    },
    cancelSharedDatabaseEdit() {
      this.sharedDatabaseEdit = { id: "", label: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false };
    },
    async saveSharedDatabaseEdit() {
      const form = this.sharedDatabaseEdit;
      if (!form.id) return;
      const toNumberOrNull = (value) => (String(value).trim() === "" ? null : Number(value));
      const managedDatabaseUpdateResponse = await this.store.api.rpcChecked({
        ManagedDatabaseUpdate: {
          id: form.id,
          env_var: form.env.trim(),
          overwrite_env: !!form.overwrite,
          skip_env: !!form.skipEnv,
          connection_limit: toNumberOrNull(form.limit),
          statement_timeout_ms: toNumberOrNull(form.timeout),
        },
      });
      if (!managedDatabaseUpdateResponse.ok) {
        this.store.toastError(managedDatabaseUpdateResponse.error);
        return;
      }
      this.store.toastOk(t("Database atualizado"));
      this.cancelSharedDatabaseEdit();
      await this.loadSharedState();
    },
    showSharedDatabase(database) {
      this.sharedDatabaseUrl = database.url;
      this.sharedDatabaseLabel = `${database.name} → ${database.envVar}`;
    },
    async createSharedDatabase() {
      const form = this.serviceFormSharedDatabase;
      if (!form.name.trim() || !form.project) {
        this.store.toastError(t("Informe o nome e o projeto consumidor"));
        return;
      }
      const toNumberOrNull = (value) => (String(value).trim() === "" ? null : Number(value));
      const managedDatabaseCreateResponse = await this.store.api.rpcChecked({
        ManagedDatabaseCreate: {
          server_service_id: this.svc.id,
          project_id: form.project,
          name: form.name.trim(),
          env_var: form.env.trim(),
          overwrite_env: !!form.overwrite,
          skip_env: !!form.skipEnv,
          connection_limit: toNumberOrNull(form.limit),
          statement_timeout_ms: toNumberOrNull(form.timeout),
        },
      });
      if (!managedDatabaseCreateResponse.ok) {
        this.store.toastError(managedDatabaseCreateResponse.error);
        return;
      }
      this.store.toastOk(t("Database criado"));
      this.serviceFormSharedDatabase.name = "";
      await this.loadSharedState();
    },
    async deleteSharedDatabase(database) {
      if (!confirm(t("Remover o database e o usuário do servidor, com todos os dados? Irreversível."))) return;
      const managedDatabaseDeleteResponse = await this.store.api.rpcChecked({ ManagedDatabaseDelete: { id: database.id } });
      if (!managedDatabaseDeleteResponse.ok) {
        this.store.toastError(managedDatabaseDeleteResponse.error);
        return;
      }
      this.sharedDatabaseUrl = "";
      await this.loadSharedState();
    },

    // Internal URL vem pronta do daemon (`shared::connection`): host real do
    // serviço, usuário/senha/database — não é mais montada aqui.
    connectionUrl: "",
    async loadConnectionUrl() {
      const serviceId = this.svc?.id;
      if (!serviceId) return;
      try {
        const serviceConnectionInfoResponse = await this.store.api.rpc({ ServiceConnectionInfo: { service_id: serviceId } });
        if (this.svc?.id === serviceId) this.connectionUrl = serviceConnectionInfoResponse.ok ? serviceConnectionInfoResponse.value?.ConnectionInfo?.internal_url || "" : "";
      } catch (_) {
        this.connectionUrl = "";
      }
    },

    get svc() {
      return this.store.serviceDetail;
    },

    // ── Volumes montados (aba Dados) ──
    volumeForm: { existing: "", name: "", target: "", readOnly: false },
    get volumesSupported() {
      return !!this.svc && !this.svc.spec.source.Compose;
    },
    get volumeMounts() {
      return (this.svc && this.svc.spec.volumes) || [];
    },
    /** Os volumes sem dono (os órfãos primeiro) para o "volume existente". */
    get volumeOptions() {
      return ((this.store.snap && this.store.snap.runtime_volumes) || [])
        // Sem dono, e não anônimo (nome de 64 hex: o motor criou para um VOLUME da imagem).
        .filter((volume) => !volume.service && !/^[0-9a-f]{64}$/.test(volume.name))
        .map((volume) => ({
          name: volume.name,
          label: volume.orphan_of ? volume.name + " — " + t`órfão: ${volume.orphan_of}` : volume.name,
          orphan: !!volume.orphan_of,
        }))
        .sort((left, right) => (left.orphan === right.orphan ? left.name.localeCompare(right.name) : left.orphan ? -1 : 1));
    },
    async attachVolume() {
      const source = (this.volumeForm.name || this.volumeForm.existing || "").trim();
      const target = (this.volumeForm.target || "").trim();
      if (!source || !target) {
        this.store.toastError(t("Escolha um volume (ou digite um nome) e o caminho no container."));
        return;
      }
      const attachResponse = await this.store.api.rpcChecked({
        ServiceVolumeAttach: {
          service_id: this.store.selectedServiceId,
          volume: { host_path: source, container_path: target, read_only: !!this.volumeForm.readOnly },
        },
      });
      this.store.toastResult(attachResponse, t`${source} montado em ${target}: vale no próximo deploy`);
      if (attachResponse.ok) {
        this.volumeForm = { existing: "", name: "", target: "", readOnly: false };
        await this.store.fetchServiceDetail(this.store.selectedServiceId);
      }
      return attachResponse;
    },
    async detachVolume(mount) {
      if (!confirm(t`Desmontar ${mount.host_path} de ${mount.container_path}?` + "\n\n"
        + t("O serviço deixa de ver esses dados no próximo deploy. Os dados ficam no servidor."))) return;
      const detachResponse = await this.store.api.rpcChecked({
        ServiceVolumeDetach: { service_id: this.store.selectedServiceId, container_path: mount.container_path },
      });
      this.store.toastResult(detachResponse, t("desmontado: vale no próximo deploy"));
      if (detachResponse.ok) await this.store.fetchServiceDetail(this.store.selectedServiceId);
      return detachResponse;
    },
    get projectName() {
      const projectId = this.svc && this.svc.spec.project_id;
      const project = ((this.store.snap && this.store.snap.projects) || []).find((project) => project.id === projectId);
      return project ? project.name : "Voltar";
    },
    get statusLabel() {
      return this.svc ? serviceStatusLabelKind(this.svc.status)[0] : "";
    },
    get statusKind() {
      return this.svc ? serviceStatusLabelKind(this.svc.status)[1] : "muted";
    },
    get warm() {
      return this.svc ? this.store.serviceWarmById?.[this.svc.id] : undefined;
    },
    get warmLabel() {
      return serviceWarmLabel(this.warm)[0];
    },
    get warmKind() {
      return serviceWarmLabel(this.warm)[1];
    },
    get warmReason() {
      return warmReasonText(this.warm?.reason);
    },
    // Toggle "aquecer depois da limpeza": o item deste serviço na lista do daemon (só serviço com
    // build tem um) e se dá para escolher agora (limpeza agendada e aquecimento ligados).
    get warmTarget() {
      return this.svc ? (this.store.warmTargets?.targets || []).find((target) => target.id === this.svc.id) : undefined;
    },
    get warmChoiceEditable() {
      return !!(this.store.warmTargets?.cleanup_enabled && this.store.warmTargets?.warm_after_cleanup);
    },
    get warmChoiceLockedReason() {
      if (!this.store.warmTargets?.cleanup_enabled) {
        return t("A limpeza automática do Docker está desligada (Settings → Manutenção): não há o que aquecer depois dela.");
      }
      return t("O aquecimento depois da limpeza está desligado em Settings → Manutenção.");
    },
    get sourceText() {
      return this.svc ? sourceSummary(this.svc.spec.source) : "—";
    },

    // ── Descrição (campo sem borda do cabeçalho; os agentes MCP leem) ──────
    // Porta de handlers/service_description.luau e do campo do projeto: grava só
    // a descrição (ServiceDescriptionSet) sozinha, 0,5 s depois da última tecla,
    // e o aviso sai só depois de 2 s sem nova gravação. Enquanto há texto não
    // gravado ou o campo está em foco, o fetch não sobrescreve. Esvaziar grava
    // direto, sem diálogo. Ver docs/arquivo/plano-descricao-do-servico.md.
    descriptionText: "",
    descriptionOriginal: "",
    descriptionServiceId: "",
    descriptionMessage: "",
    descriptionPending: false,
    descriptionFocused: false,
    descriptionSaveTimer: null,
    descriptionToastTimer: null,
    /** Não atropela um rascunho: só troca o texto se for outro serviço ou se não há edição em curso. */
    loadDescription() {
      const service = this.svc;
      if (!service) return;
      const text = service.spec.description || "";
      const sameService = this.descriptionServiceId === service.id;
      this.descriptionOriginal = text;
      if (!sameService || (!this.descriptionPending && !this.descriptionFocused)) {
        this.descriptionText = text;
        this.descriptionMessage = "";
      }
      this.descriptionServiceId = service.id;
    },
    descriptionInput() {
      this.descriptionPending = true;
      clearTimeout(this.descriptionSaveTimer);
      this.descriptionSaveTimer = setTimeout(() => this.descriptionSave(), 500);
    },
    descriptionBlur() {
      this.descriptionFocused = false;
      if (!this.descriptionPending) this.loadDescription();
    },
    async descriptionSave() {
      const serviceId = this.store.selectedServiceId;
      const text = this.descriptionText.trim();
      // Trocou de serviço no meio do debounce ou nada mudou: nada a gravar.
      if (serviceId !== this.descriptionServiceId || text === this.descriptionOriginal.trim()) {
        this.descriptionPending = false;
        if (!this.descriptionFocused) this.loadDescription();
        return null;
      }
      const setResponse = await this.store.api.rpcChecked({
        ServiceDescriptionSet: { service_id: serviceId, description: text },
      });
      this.descriptionPending = false;
      if (setResponse.ok && setResponse.value?.Service) {
        const saved = setResponse.value.Service.spec.description || "";
        this.descriptionText = saved;
        this.descriptionOriginal = saved;
        this.descriptionMessage = t("salvo");
        // Só a descrição muda no detalhe local: o watch de serviceDetail ignora
        // mudança de nome e descrição, então o form da aba General não é reiniciado.
        if (this.store.serviceDetail && this.store.serviceDetail.id === serviceId) {
          this.store.serviceDetail.spec.description = text || null;
        }
        this.store.refreshNow();
        clearTimeout(this.descriptionToastTimer);
        this.descriptionToastTimer = setTimeout(() => this.store.toastOk(t("Descrição salva")), 2000);
      } else {
        this.descriptionMessage = t("erro: ") + setResponse.error;
        this.store.toastError(t("erro: ") + setResponse.error);
      }
      return setResponse;
    },

    // ── General → edição de origem (Compose / Git / Zip) ────────────────
    // Porta de handlers/services.luau (compose_save/compose_cancel/gen_save/
    // archive_upload/gitea_provider_pick/gitea_repo_pick) + service.gv
    // ~L192-566. `initGeneralForm()` sincroniza os campos locais com o spec
    // atual — chamado ao abrir a aba, mesmo padrão de initHealthcheckForm/initAdvancedForm.
    composeText: "",
    composeVolume: { open: false, choice: "", options: [] }, // "Usar volume existente" do editor do Compose
    async openComposeVolume() {
      const volumeListResponse = await this.store.api.rpc("VolumeList");
      const volumes = (volumeListResponse.ok && volumeListResponse.value?.Volumes) || [];
      const options = volumes
        .filter((volume) => !volume.anonymous && (volume.mounts || []).length === 0 && !volume.in_use)
        .map((volume) => ({
          name: volume.name,
          label: volume.orphan_of ? volume.name + " — " + t`órfão: ${volume.orphan_of}` : volume.name,
          orphan: !!volume.orphan_of,
        }))
        .sort((left, right) => (left.orphan === right.orphan ? left.name.localeCompare(right.name) : left.orphan ? -1 : 1));
      this.composeVolume = { open: true, choice: "", options };
      return null;
    },
    async insertComposeVolume() {
      if (!this.composeVolume.choice) return;
      const insertResponse = await this.store.api.rpcChecked({
        ComposeInsertExternalVolume: { content: this.composeText, volume_name: this.composeVolume.choice },
      });
      if (insertResponse.ok && insertResponse.value?.ComposeWithVolume) {
        this.composeText = insertResponse.value.ComposeWithVolume.content;
        this.composeVolume.open = false;
        this.store.toastOk(t`Volume declarado. Monte num serviço com \`- ${insertResponse.value.ComposeWithVolume.key}:/caminho\` e salve.`);
      } else {
        this.store.toastError("erro: " + insertResponse.error);
      }
      return insertResponse;
    },
    composeOriginal: "",
    // Renomear (aba General). Porta de save_service_name em handlers/services.luau.
    editName: "",
    providerTab: "git", // "git" | "gitea" | "registry" | "zip"
    registryPickerRepo: "",
    registryPickerTag: "",
    registryPickerTags: [],
    registryPickerMessage: "",
    serviceFormRepoUrl: "",
    serviceFormBranch: "",
    serviceFormGeneralPort: "",
    serviceFormUsername: "",
    serviceFormCredentials: "",
    serviceFormBuildPath: "",
    serviceFormWatchPaths: "",
    serviceFormSubmodules: false,
    serviceFormDockerfile: "",
    serviceFormContextPath: "",
    serviceFormBuildStage: "",
    serviceFormArchivePort: "",
    giteaProviderId: "",
    giteaProviders: [],
    giteaRepoFullName: "",
    giteaRepos: [],
    giteaBranches: [],
    giteaMessage: "",
    archiveFile: null,
    archiveMessage: "",

    get isCompose() {
      return !!this.svc?.spec?.source?.Compose;
    },

    async initGeneralForm() {
      const spec = this.svc?.spec;
      if (!spec) return;
      this.editName = spec.name;
      if (spec.source.Compose) {
        this.composeText = spec.source.Compose.content || "";
        this.composeOriginal = this.composeText;
        return;
      }
      this.serviceFormGeneralPort = String(spec.port ?? "");
      this.serviceFormArchivePort = this.serviceFormGeneralPort;
      const git = spec.source.Git;
      if (git) {
        this.serviceFormRepoUrl = git.url || "";
        this.serviceFormBranch = git.branch || "main";
        this.serviceFormUsername = git.username || "";
        this.serviceFormCredentials = git.credentials || "";
        this.serviceFormBuildPath = git.root_path || ".";
        this.serviceFormWatchPaths = (git.watch_paths || []).join(", ");
        this.serviceFormSubmodules = !!git.submodules;
        this.serviceFormDockerfile = git.dockerfile_path || "Dockerfile";
        this.serviceFormContextPath = git.build_context || ".";
        this.serviceFormBuildStage = git.build_stage || "";
        this.giteaProviderId = git.provider_id || "";
        // Até a lista da conta chegar, o repositório aparece pelo endereço gravado.
        this.giteaRepoFullName = git.provider_id ? git.url || "" : "";
        this.giteaRepos = [];
        this.giteaBranches = withBranch([], this.serviceFormBranch);
        this.providerTab = git.provider_id ? "gitea" : "git";
        // Repõe a lista de contas (o picker não guarda full_name/branches no
        // spec — só url/branch já resolvidos, que os campos acima preenchem).
        if (this.providerTab === "gitea") {
          this.giteaLoadCurrent(git);
          await this.setProviderTab("gitea");
        }
      } else {
        this.serviceFormRepoUrl = spec.source.Registry?.image || "";
        this.serviceFormBranch = "main";
        this.serviceFormUsername = "";
        this.serviceFormCredentials = "";
        this.serviceFormBuildPath = ".";
        this.serviceFormWatchPaths = "";
        this.serviceFormSubmodules = false;
        this.serviceFormDockerfile = "Dockerfile";
        this.serviceFormContextPath = ".";
        this.serviceFormBuildStage = "";
        this.giteaProviderId = "";
        this.providerTab = spec.source.Registry ? "registry" : "git";
        if (spec.source.Registry) await this.registryPickerLoad(spec.source.Registry.image || "");
      }
    },

    /** Repositórios do registry embutido (snapshot), sem filtro de busca. */
    get registryPickerRepos() {
      return this.store.snap?.registry_repos || [];
    },

    /** Loopback do registry embutido: o endereço que o deploy reconhece sem DNS/ACME. */
    get registryLoopback() {
      const registryStatus = this.store.snap?.registry_status;
      return `127.0.0.1:${registryStatus ? registryStatus.port : 5100}`;
    },

    /** Imagem montada pela seleção; vazia até haver repositório E tag. */
    get registryPickerImage() {
      if (!this.registryPickerRepo || !this.registryPickerTag) return "";
      return `${this.registryLoopback}/${this.registryPickerRepo}:${this.registryPickerTag}`;
    },

    /** Porta de registry_picker_load (GUI): separa `host/repo:tag`; o host é descartado. */
    async registryPickerLoad(image) {
      let rest = image;
      const slash = rest.indexOf("/");
      if (slash > 0) {
        const first = rest.slice(0, slash);
        if (/[.:]/.test(first) || first === "localhost") rest = rest.slice(slash + 1);
      }
      const match = rest.match(/^(.+):([^:/]+)$/);
      this.registryPickerRepo = match ? match[1] : rest;
      this.registryPickerTag = match ? match[2] : "";
      // Ao abrir a tela ninguém pediu as tags: com o registry desligado, ou uma imagem de fora dele,
      // um aviso de erro a cada serviço aberto só atrapalha. Escolher um repositório avisa.
      await this.registryPickerFetchTags({ quiet: true });
    },

    async registryPickerRepoPick(repo) {
      this.registryPickerRepo = repo || "";
      this.registryPickerTag = "";
      await this.registryPickerFetchTags();
    },

    async registryPickerFetchTags({ quiet = false } = {}) {
      this.registryPickerTags = [];
      this.registryPickerMessage = "";
      if (!this.registryPickerRepo) return;
      this.registryPickerMessage = t("carregando tags…");
      const registryTagListResponse = await this.store.api.rpc({ RegistryTagList: { repo: this.registryPickerRepo } });
      this.registryPickerMessage = "";
      if (registryTagListResponse.ok && registryTagListResponse.value?.RegistryTags) {
        this.registryPickerTags = registryTagListResponse.value.RegistryTags;
      } else if (!quiet) {
        this.store.toastError(t("erro ao listar tags"));
      }
    },

    /** O que o rename muda (ou não) para este tipo de serviço. */
    get renameNote() {
      return this.isCompose
        ? t("A stack e os volumes do Docker não mudam com o nome: os dados continuam os mesmos.")
        : t("O hostname interno (rp_<nome>) só passa a valer no próximo deploy. ") +
            t("Outros serviços que usam o nome antigo em variáveis de ambiente precisam ser atualizados.");
    },

    // ── Título do cabeçalho = nome editável no lugar ─────────────────
    // Porta de handlers/services.luau::service_title_change: sem botão; grava
    // 0,5 s depois da última tecla e só avisa ("Nome salvo") quando passam 2 s
    // sem nova gravação. Enquanto há texto não gravado ou o campo está em
    // foco, o fetch/snapshot não sobrescreve o que está sendo digitado.
    titleDraft: "",
    titlePending: false,
    titleFocused: false,
    titleSaveTimer: null,
    titleToastTimer: null,
    titleServiceId: null,

    syncTitleField() {
      const svc = this.svc;
      const serviceId = svc ? svc.id : null;
      if (serviceId !== this.titleServiceId) {
        this.titleServiceId = serviceId;
        clearTimeout(this.titleSaveTimer);
        this.titlePending = false;
      } else if (this.titlePending || this.titleFocused) {
        return;
      }
      this.titleDraft = svc ? svc.spec.name : "";
    },
    titleInput() {
      this.titlePending = true;
      clearTimeout(this.titleSaveTimer);
      this.titleSaveTimer = setTimeout(() => this.titleSave(), 500);
    },
    titleBlur() {
      this.titleFocused = false;
      if (!this.titlePending) this.syncTitleField();
    },
    async titleSave() {
      const svc = this.svc;
      const name = this.titleDraft.trim();
      // Saiu do serviço, campo vazio (nunca é gravado) ou nada mudou: nada a gravar.
      if (!svc || svc.id !== this.titleServiceId || !name || name === svc.spec.name) {
        this.titlePending = false;
        if (!this.titleFocused) this.syncTitleField();
        return;
      }
      const spec = JSON.parse(JSON.stringify(svc.spec));
      spec.name = name;
      const response = await this.store.api.rpcChecked({ ServiceUpdate: { id: svc.id, spec } });
      this.titlePending = false;
      if (response.ok) {
        // Só o nome muda no detalhe local (o watch de serviceDetail ignora
        // mudança só de nome, então o form da aba General não é reiniciado).
        if (this.store.serviceDetail && this.store.serviceDetail.id === svc.id) {
          this.store.serviceDetail.spec.name = name;
        }
        this.store.refreshNow();
        clearTimeout(this.titleToastTimer);
        this.titleToastTimer = setTimeout(() => this.store.toastOk(t("Nome salvo")), 2000);
      } else {
        this.store.toastError(String(response.error));
      }
    },

    // (legado: o card "Nome do serviço" + botão "Renomear" da aba General foi
    // substituído pelo título editável acima, como na GUI; mantido por referência.)
    /** Unicidade dentro do projeto é checada no daemon (a mensagem volta no toast). */
    async renameService() {
      const name = this.editName.trim();
      if (!name) {
        this.store.toastError(t("Informe o nome do serviço"));
        return;
      }
      if (name === this.svc.spec.name) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.name = name;
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("serviço renomeado"));
      if (saveServiceSpecResult.ok) this.editName = name;
    },

    async saveCompose() {
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.source = { Compose: { content: this.composeText } };
      await this.store.saveServiceSpec(spec, t("compose salvo"));
    },
    cancelCompose() {
      this.composeText = this.composeOriginal;
    },

    async setProviderTab(tab) {
      this.providerTab = tab;
      if (tab === "gitea" && this.giteaProviders.length === 0) {
        this.giteaMessage = t("carregando contas…");
        const gitProviderListResponse = await this.store.api.rpc("GitProviderList");
        if (gitProviderListResponse.ok && gitProviderListResponse.value?.GitProviders) {
          this.giteaProviders = gitProviderListResponse.value.GitProviders;
          this.giteaMessage = "";
        } else {
          this.giteaMessage = "";
          this.store.toastError(t("erro ao listar contas conectadas"));
        }
      }
    },

    /** As listas da conta que o serviço já usa, sem mudar o repositório nem a branch gravados. */
    async giteaLoadCurrent(git) {
      const serviceId = this.svc?.id;
      const isCurrent = () => this.svc?.id === serviceId && this.giteaProviderId === git.provider_id && this.serviceFormRepoUrl === git.url;
      const reposResponse = await this.store.api.rpc({ GitRepoList: { provider_id: git.provider_id } });
      const repos = reposResponse.ok ? reposResponse.value?.GitRepos : null;
      if (!repos || !isCurrent()) return;
      this.giteaRepos = repos;
      // Pelo id, quando há: a URL gravada pode ser de antes de um rename.
      const current = repos.find((repo) => (git.repo_id && repo.id ? repo.id === git.repo_id : repo.clone_url === git.url));
      if (!current) return;
      this.giteaRepoFullName = current.full_name;
      const branchesResponse = await this.store.api.rpc({
        GitBranchList: { provider_id: git.provider_id, repo_full_name: current.full_name },
      });
      const branches = branchesResponse.ok ? branchesResponse.value?.GitBranches : null;
      if (branches && isCurrent()) this.giteaBranches = withBranch(branches, this.serviceFormBranch);
    },

    async giteaProviderPick(providerId) {
      this.giteaProviderId = providerId || "";
      this.giteaRepoFullName = "";
      this.giteaRepos = [];
      this.giteaBranches = [];
      if (!this.giteaProviderId) return;
      this.giteaMessage = t("carregando repositórios…");
      const gitRepoListResponse = await this.store.api.rpc({ GitRepoList: { provider_id: this.giteaProviderId } });
      if (gitRepoListResponse.ok && gitRepoListResponse.value?.GitRepos) {
        this.giteaRepos = gitRepoListResponse.value.GitRepos;
        this.giteaMessage = t`${gitRepoListResponse.value.GitRepos.length} repositório(s)`;
      } else {
        this.giteaMessage = "";
        this.store.toastError(t("erro ao listar repositórios"));
      }
    },

    async giteaRepoPick(fullName) {
      if (!fullName) return;
      this.giteaRepoFullName = fullName;
      const repo = this.giteaRepos.find((giteaRepo) => giteaRepo.full_name === fullName);
      if (repo?.clone_url) this.serviceFormRepoUrl = repo.clone_url;
      if (repo?.default_branch) this.serviceFormBranch = repo.default_branch;
      this.giteaBranches = [];
      if (!this.giteaProviderId) return;
      this.giteaMessage = t("carregando branches…");
      const gitBranchListResponse = await this.store.api.rpc({
        GitBranchList: { provider_id: this.giteaProviderId, repo_full_name: fullName },
      });
      if (gitBranchListResponse.ok && gitBranchListResponse.value?.GitBranches) {
        this.giteaBranches = withBranch(gitBranchListResponse.value.GitBranches, this.serviceFormBranch);
        this.giteaMessage = "";
      } else {
        this.giteaMessage = "";
        this.store.toastError(t("erro ao listar branches"));
      }
    },

    /** Porta de handlers/services.luau::gen_save — mesma heurística
     * looksLikeGitUrl decide Git vs Registry quando a origem ainda não é Git. */
    async saveSource() {
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      const port = Number(this.serviceFormGeneralPort);
      if (Number.isFinite(port) && port > 0) spec.port = Math.floor(port);
      const repo = this.serviceFormRepoUrl.trim();
      const watch = this.serviceFormWatchPaths
        .split(",")
        .map((part) => part.trim())
        .filter(Boolean);
      const git = {
        Git: {
          url: repo,
          branch: this.serviceFormBranch.trim() || "main",
          root_path: this.serviceFormBuildPath.trim() || ".",
          watch_paths: watch,
          submodules: this.serviceFormSubmodules,
          dockerfile_path: this.serviceFormDockerfile.trim() || "Dockerfile",
          build_context: this.serviceFormContextPath.trim() || ".",
          build_stage: this.serviceFormBuildStage.trim() || null,
          credentials: this.serviceFormCredentials.trim() || null,
          username: this.serviceFormUsername.trim() || null,
          provider_id: this.giteaProviderId || null,
        },
      };
      if (this.providerTab === "registry") {
        const image = this.registryPickerImage;
        if (!image) {
          this.store.toastWarn(t("escolha o repositório e a tag"));
          return;
        }
        spec.source = { Registry: { image } };
      } else if (spec.source.Git || looksLikeGitUrl(repo)) {
        spec.source = git;
      } else {
        spec.source = { Registry: { image: repo } };
      }
      await this.store.saveServiceSpec(spec, t("origem salva"));
    },

    onArchiveFileChange(event) {
      this.archiveFile = event.target.files?.[0] || null;
    },

    async uploadArchive() {
      if (!this.archiveFile) {
        this.store.toastWarn(t("selecione um arquivo .zip"));
        return;
      }
      this.archiveMessage = t("enviando zip…");
      const uploadArchiveResult = await this.store.api.uploadArchive(this.svc.id, this.archiveFile);
      if (uploadArchiveResult.ok) {
        this.archiveMessage = "";
        this.archiveFile = null;
        this.store.toastOk(t("zip enviado"));
        await this.store.fetchServiceDetail(this.svc.id);
        await this.store.refreshNow();
      } else {
        this.archiveMessage = "";
        this.store.toastError("erro: " + uploadArchiveResult.error);
      }
      if (this.serviceFormArchivePort) {
        const spec = JSON.parse(JSON.stringify(this.svc.spec));
        const port = Number(this.serviceFormArchivePort);
        if (Number.isFinite(port) && port > 0) {
          spec.port = Math.floor(port);
          await this.store.saveServiceSpec(spec);
        }
      }
    },

    // ── Connection ────────────────────────────────────────────────────
    copyMessage: "",
    async copyToClipboard(text) {
      try {
        await navigator.clipboard.writeText(text || "");
        this.copyMessage = "copiado!";
        setTimeout(() => (this.copyMessage = ""), 1500);
        this.store.toastOk(t("Copiado"));
      } catch {
        this.store.toastError(t("não foi possível copiar"));
      }
    },

    /** Containers reais em execução para este serviço: só vêm no snapshot
     * (ManagedContainer[], anexado por http_api.rs::snapshot), não no
     * `Service` cru de `ServiceGet` — daí o cross-reference pelo id. */
    get liveContainers() {
      const store = this.store;
      const entry = ((store.snap && store.snap.services) || []).find((serviceEntry) => serviceEntry.service.id === this.svc?.id);
      const list = entry?.service.containers || [];
      const colorFor = (state) => {
        if (state === "running") return "ok";
        if (state === "restarting" || state === "created" || state === "paused") return "warn";
        return "muted";
      };
      return list.map((item) => ({
        id: item.id,
        idShort: (item.id || "").slice(0, 12),
        name: item.name || "—",
        state: item.state || "—",
        kind: colorFor(item.state),
      }));
    },

    get connectionInfo() {
      const service = this.svc;
      if (!service) return null;
      const spec = service.spec;
      const domain = spec.domains?.[0]?.domain || spec.domain || "";
      const tls = spec.domains?.[0]?.tls ?? spec.tls_enabled ?? false;
      const safe = safeName(spec.name);
      return {
        port: spec.port,
        hostPort: spec.host_port || "—",
        domain: domain || "—",
        tls: tls ? "enabled" : "disabled",
        databaseKind: spec.product || null,
        internalUrl: this.connectionUrl || "—",
        externalUrl: externalUrl(domain, tls, spec.host_port, spec.product, this.store.api.baseUrl, spec.env_vars),
      };
    },

    get envVars() {
      const service = this.svc;
      if (!service) return [];
      return envRowsWithComments(service.spec.env_vars, service.spec.env_comments);
    },

    /** Os secrets que uma variável deste serviço pode usar: os do serviço e, depois, os do projeto
     * (menos os que um do serviço com o mesmo nome esconde — no deploy o do serviço vale antes). */
    get envSecretChoices() {
      const own = this.serviceSecrets.map((name) => ({ name, label: name }));
      const projectSecrets = (this.store.snap?.projects || []).find((project) => project.id === this.svc?.spec?.project_id)?.secrets || [];
      const inherited = projectSecrets
        .filter((name) => !this.serviceSecrets.includes(name))
        .map((name) => ({ name, label: t`${name} (projeto)` }));
      return [...own, ...inherited];
    },

    toggleEnvSecretMode() {
      this.newEnvIsSecret = !this.newEnvIsSecret;
      this.newEnvValue = "";
    },

    async addEnvVar() {
      if (!this.newEnvKey.trim()) return;
      if (this.newEnvIsSecret && !this.newEnvValue.trim()) {
        this.store.toastWarn(t("escolha um secret"));
        return;
      }
      if (!confirmEnvKey(this.store, this.newEnvKey.trim(), this.svc.spec.env_vars)) return;
      // JSON round-trip (não structuredClone): this.svc.spec é um Proxy
      // reativo do Alpine — o clonador estrutural nativo do browser não
      // sabe copiá-lo (DataCloneError). O JSON round-trip descarta a
      // reatividade de forma segura, já que o ServiceSpec é sempre dados
      // planos (sem funções/Date/referências circulares).
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.env_vars = spec.env_vars.filter((envVar) => envVar.key !== this.newEnvKey.trim());
      // Como a GUI (services.luau::env_add): `secret:NOME` digitado também vira referência.
      spec.env_vars.push({ key: this.newEnvKey.trim(), value: envValueFromDraft(this.newEnvValue, this.newEnvIsSecret) });
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("variável salva"));
      if (saveServiceSpecResult.ok) {
        this.newEnvKey = "";
        this.newEnvValue = "";
        this.newEnvIsSecret = false;
      }
    },

    /** Nomes dos secrets do serviço aberto (`SecretList` com `service_id`). */
    async loadServiceSecrets() {
      const serviceId = this.svc?.id;
      const projectId = this.svc?.spec?.project_id;
      if (!serviceId || !projectId) {
        this.serviceSecrets = [];
        return;
      }
      try {
        const secretListResponse = await this.store.api.rpc({ SecretList: { project_id: projectId, service_id: serviceId } });
        if (this.svc?.id === serviceId) this.serviceSecrets = secretListResponse.ok ? secretListResponse.value?.SecretNames || [] : [];
      } catch (_) {
        this.serviceSecrets = [];
      }
    },

    /** 👁: pede o valor ao daemon (SecretReveal grava auditoria: quem, qual, quando; nunca o valor). */
    async revealServiceSecret(name) {
      if (!confirm(t`Ver o valor do secret "${name}"? O valor vai aparecer na tela e o acesso fica registrado na auditoria do servidor (quem, qual secret e quando; nunca o valor).`)) return;
      const secretRevealResponse = await this.store.api.rpc({
        SecretReveal: { project_id: this.svc.spec.project_id, service_id: this.svc.id, name },
      });
      const value = secretRevealResponse.ok ? secretRevealResponse.value?.SecretValue : undefined;
      if (value === undefined) {
        this.store.toastError(secretRevealResponse.error || t("não foi possível ler o secret"));
        return;
      }
      this.revealedSecrets = { ...this.revealedSecrets, [name]: value };
    },
    hideServiceSecret(name) {
      const { [name]: _hidden, ...rest } = this.revealedSecrets;
      this.revealedSecrets = rest;
    },
    copyServiceSecret(name) {
      return this.store.copyText(this.revealedSecrets[name] ?? "", t("valor"));
    },

    /** Cria (ou sobrescreve) um secret do serviço; o novo valor vale no próximo deploy. */
    async addServiceSecret() {
      const name = this.newServiceSecretName.trim();
      if (!name || !this.newServiceSecretValue) {
        this.store.toastError(t("Preencha nome e valor do secret"));
        return;
      }
      const secretSetResponse = await this.store.api.rpcChecked({
        SecretSet: { project_id: this.svc.spec.project_id, service_id: this.svc.id, name, value: this.newServiceSecretValue },
      });
      this.store.toastResult(secretSetResponse, t`secret ${name} salvo — vale no próximo deploy`);
      if (secretSetResponse.ok) {
        this.newServiceSecretName = "";
        this.newServiceSecretValue = "";
        await this.loadServiceSecrets();
      }
    },

    async deleteServiceSecret(name) {
      if (!confirm(t`Remover o secret "${name}"? Serviços que o referenciam vão falhar no próximo deploy.`)) return;
      const secretDeleteResponse = await this.store.api.rpcChecked({
        SecretDelete: { project_id: this.svc.spec.project_id, service_id: this.svc.id, name },
      });
      this.store.toastResult(secretDeleteResponse, t`secret ${name} removido`);
      if (secretDeleteResponse.ok) await this.loadServiceSecrets();
    },

    /** "🔒" numa variável em claro: o valor passa a ser guardado cifrado e a variável vira uma
     * referência ao secret de mesmo nome (o valor não muda). */
    async envToSecret(key) {
      if (!confirm(t`Mover a variável "${key}" para secret? O valor passa a ser guardado cifrado.`)) return;
      const secretMoveResponse = await this.store.api.rpcChecked({
        SecretMove: { project_id: this.svc.spec.project_id, service_id: this.svc.id, name: key, op: "EnvToSecret" },
      });
      this.store.toastResult(secretMoveResponse, t`variável ${key} movida para secret`);
      if (secretMoveResponse.ok) {
        await this.store.fetchServiceDetail(this.svc.id);
        await this.store.refreshNow();
        await this.loadServiceSecrets();
      }
    },

    // ── Edição no lugar da chave/valor de uma variável DESTE serviço ────────
    // Mesmo desenho do projeto (ver `envEdit` em project_detail.js): a linha vira um input; Enter ou
    // clicar fora grava (se mudou), Esc desiste. Chave: EnvKeyRename; valor: EnvValueSet.
    // Substituído pela linha editável com OK + confirmação (env_rows.js), 2026-11-16. Fica
    // comentado para referência; pode ser apagado quando o desenho novo assentar.
    // envEdit: null,
    // startEnvEdit(row, field) {
    //   this.envEdit = { key: row.key, field, draft: field === "key" ? row.key : row.isSecret ? row.secretName : row.value };
    // },
    // isEnvEditing(key, field) {
    //   return !!this.envEdit && this.envEdit.key === key && this.envEdit.field === field;
    // },
    // cancelEnvEdit() {
    //   this.envEdit = null;
    // },
    // async commitEnvEdit(row) {
    //   const edit = this.envEdit;
    //   if (!edit) return;
    //   this.envEdit = null; // antes do await: o blur que vem junto com o Enter não grava duas vezes
    //   const scope = { project_id: this.svc.spec.project_id, service_id: this.svc.id };
    //   let response;
    //   if (edit.field === "key") {
    //     const to = edit.draft.trim();
    //     if (!to || to === row.key) return;
    //     response = await this.store.api.rpcChecked({ EnvKeyRename: { ...scope, from: row.key, to } });
    //     this.store.toastResult(response, t`renomeado: ${row.key} → ${to}`);
    //   } else {
    //     const current = row.isSecret ? row.secretName : row.value;
    //     if (edit.draft === current) return;
    //     response = await this.store.api.rpcChecked({
    //       EnvValueSet: { ...scope, key: row.key, value: envValueFromDraft(edit.draft, row.isSecret) },
    //     });
    //     this.store.toastResult(response, t`valor de ${row.key} salvo`);
    //   }
    //   if (response.ok) {
    //     await this.store.fetchServiceDetail(this.svc.id);
    //     await this.store.refreshNow();
    //     await this.loadServiceSecrets();
    //   }
    // },

    /** ✏️: renomeia a chave de uma variável (`kind` "env") ou o nome de um secret ("secret") DESTE
     * serviço, sem o valor passar pela tela. Ver `projectRename` em project_detail.js. */
    async serviceRename(kind, from) {
      const answer = prompt(t`Renomear "${from}" para:`, from);
      const to = answer === null ? "" : answer.trim();
      if (!to || to === from) return;
      const body = { project_id: this.svc.spec.project_id, service_id: this.svc.id, from, to };
      const renameResponse = await this.store.api.rpcChecked(
        kind === "secret" ? { SecretRename: body } : { EnvKeyRename: body },
      );
      this.store.toastResult(renameResponse, t`renomeado: ${from} → ${to}`);
      if (renameResponse.ok) {
        await this.store.fetchServiceDetail(this.svc.id);
        await this.store.refreshNow();
        await this.loadServiceSecrets();
      }
    },

    async serviceMove(op, name, doneMessage) {
      const secretMoveResponse = await this.store.api.rpcChecked({
        SecretMove: { project_id: this.svc.spec.project_id, service_id: this.svc.id, name, op },
      });
      this.store.toastResult(secretMoveResponse, doneMessage);
      if (secretMoveResponse.ok) {
        await this.store.fetchServiceDetail(this.svc.id);
        await this.store.refreshNow();
        await this.loadServiceSecrets();
      }
    },
    /** 🔓: volta a ser variável em claro (o valor deixa de ser cifrado). */
    serviceSecretToEnv(name) {
      if (!confirm(t`O valor de "${name}" deixa de ser cifrado e passa a aparecer em claro na variável (e no estado versionado). Continuar?`)) return;
      return this.serviceMove("SecretToEnv", name, t`secret ${name} movido para variável`);
    },
    /** ↑: do serviço para o projeto (todos os serviços do projeto passam a enxergar). */
    serviceSecretToProject(name) {
      if (!confirm(t`O secret "${name}" passa a valer para todos os serviços deste projeto. Continuar?`)) return;
      return this.serviceMove("ServiceSecretToProject", name, t`secret ${name} movido para o projeto`);
    },
    envToProject(key) {
      if (!confirm(t`A variável "${key}" passa a valer para todos os serviços deste projeto. Continuar?`)) return;
      return this.serviceMove("EnvServiceToProject", key, t`variável ${key} movida para o projeto`);
    },

    async deleteEnvVar(key) {
      if (!confirm(t`Remover a variável "${key}" deste serviço?`)) return;
      // JSON round-trip (não structuredClone): this.svc.spec é um Proxy
      // reativo do Alpine — o clonador estrutural nativo do browser não
      // sabe copiá-lo (DataCloneError). O JSON round-trip descarta a
      // reatividade de forma segura, já que o ServiceSpec é sempre dados
      // planos (sem funções/Date/referências circulares).
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.env_vars = spec.env_vars.filter((envVar) => envVar.key !== key);
      await this.store.saveServiceSpec(spec, t("variável removida"));
    },

    // ── Editor .env de texto (toggle "Exportar"/".env") ───────────────
    envTextOpen: false,
    envText: "",
    openEnvText() {
      this.envText = dotenvFromVars(this.svc.spec.env_vars, this.svc.spec.env_comments);
      this.envTextOpen = true;
    },
    closeEnvText() {
      this.envTextOpen = false;
    },
    async saveEnvText() {
      const { vars, comments, errors } = parseDotenv(this.envText);
      if (errors.length) {
        this.store.toastError(dotenvErrorsMessage(errors));
        return;
      }
      // JSON round-trip (não structuredClone): this.svc.spec é um Proxy
      // reativo do Alpine — o clonador estrutural nativo do browser não
      // sabe copiá-lo (DataCloneError). O JSON round-trip descarta a
      // reatividade de forma segura, já que o ServiceSpec é sempre dados
      // planos (sem funções/Date/referências circulares).
      if (!confirm(t("Substituir todas as variáveis deste serviço pelo texto do editor?"))) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.env_vars = vars;
      spec.env_comments = comments;
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("variáveis salvas"));
      if (saveServiceSpecResult.ok) this.envTextOpen = false;
    },

    get domains() {
      const service = this.svc;
      if (!service) return [];
      return (service.spec.domains || []).map((domain) => ({
        domain: domain.domain,
        port: domain.port ?? service.spec.port,
        tls: !!domain.tls,
      }));
    },

    async addDomain() {
      if (!this.newDomain.trim()) return;
      // JSON round-trip (não structuredClone): this.svc.spec é um Proxy
      // reativo do Alpine — o clonador estrutural nativo do browser não
      // sabe copiá-lo (DataCloneError). O JSON round-trip descarta a
      // reatividade de forma segura, já que o ServiceSpec é sempre dados
      // planos (sem funções/Date/referências circulares).
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.domains = spec.domains || [];
      spec.domains.push({
        domain: this.newDomain.trim(),
        port: this.newDomainPort ? Number(this.newDomainPort) : null,
        tls: this.newDomainTls,
      });
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("domínio adicionado"));
      if (saveServiceSpecResult.ok) {
        this.newDomain = "";
        this.newDomainPort = "";
        this.newDomainTls = false;
      }
    },

    async deleteDomain(domain) {

      if (!confirm(t`Remover o domínio ${domain}?` + "\n\n" + t("O domínio deixa de apontar para este serviço agora."))) return;
      // JSON round-trip (não structuredClone): this.svc.spec é um Proxy
      // reativo do Alpine — o clonador estrutural nativo do browser não
      // sabe copiá-lo (DataCloneError). O JSON round-trip descarta a
      // reatividade de forma segura, já que o ServiceSpec é sempre dados
      // planos (sem funções/Date/referências circulares).
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.domains = (spec.domains || []).filter((route) => route.domain !== domain);
      await this.store.saveServiceSpec(spec, t("domínio removido"));
    },

    // ── Portas TCP do host ────────────────────────────────────────────
    // Cada porta liga uma porta do host a uma porta do container. Host vazio = "Automática" (0: o daemon
    // escolhe uma livre e a libera no firewall); container vazio = a porta padrão do serviço.
    get tcpPorts() {
      const service = this.svc;
      if (!service) return [];
      return tcpRoutes(service.spec).map((route) => ({
        hostPort: route.host_port,
        containerPort: route.container_port ?? service.spec.port,
        label: route.label || "",
        tls: route.tls === true,
        // HTTPS sem domínio próprio: o certificado é o do nome do servidor (a webui é servida pelo
        // próprio daemon, então o nome na barra do navegador é o domínio da API).
        url: route.tls === true && route.host_port ? `https://${location.hostname}:${route.host_port}` : "",
      }));
    },

    // Mesmo idioma de domains: move o `host_port` legado para a lista e manda `host_port: null` (o daemon
    // recalcula o espelho; mandar o antigo junto faria uma lista esvaziada voltar por ele).
    tcpSpec() {
      // JSON round-trip: this.svc.spec é um Proxy reativo do Alpine (ver saveEnvText).
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.tcp_ports = tcpRoutes(spec).map((route) => ({ ...route }));
      spec.host_port = null;
      return spec;
    },

    async addTcpPort() {
      const parse = (text) => {
        const value = Number(String(text).trim());
        return Number.isInteger(value) && value >= 1 && value <= 65535 ? value : null;
      };
      const hostText = String(this.newTcpHost).trim();
      const containerText = String(this.newTcpContainer).trim();
      const hostPort = hostText === "" ? 0 : parse(hostText);
      if (hostPort === null) {
        this.store.toastError(t("porta do host inválida (1 a 65535, ou vazia para automática)"));
        return;
      }
      const containerPort = containerText === "" ? null : parse(containerText);
      if (containerText !== "" && containerPort === null) {
        this.store.toastError(t("porta do container inválida (1 a 65535, ou vazia para a padrão)"));
        return;
      }
      const route = { host_port: hostPort };
      if (containerPort !== null) route.container_port = containerPort;
      if (this.newTcpLabel.trim()) route.label = this.newTcpLabel.trim();
      route.tls = !!this.newTcpTls;
      const spec = this.tcpSpec();
      // mesma porta do host (manual) = editar a que existe
      const existing = hostPort === 0 ? -1 : spec.tcp_ports.findIndex((r) => r.host_port === hostPort);
      if (existing >= 0) spec.tcp_ports[existing] = route;
      else spec.tcp_ports.push(route);
      const result = await this.store.saveServiceSpec(spec, t("porta adicionada"));
      if (result.ok) {
        this.newTcpHost = "";
        this.newTcpContainer = "";
        this.newTcpLabel = "";
        this.newTcpTls = false;
      }
    },

    // Liga/desliga o HTTPS de uma porta (docs/plano-porta-tcp-com-https.md). Pede confirmação: quem já
    // usa a porta no outro modo para de conseguir conectar.
    async toggleTcpTls(hostPort) {
      const spec = this.tcpSpec();
      const route = spec.tcp_ports.find((r) => r.host_port === hostPort);
      if (!route) return;
      const enabling = route.tls !== true;
      const message = enabling
        ? t`Ligar HTTPS na porta ${hostPort}?` + "\n\n" + t("O daemon passa a fazer o TLS na entrada com o certificado do servidor. Quem conecta em texto puro (HTTP, ou um banco/fila) deixa de conseguir.")
        : t`Desligar HTTPS na porta ${hostPort}?` + "\n\n" + t("A porta volta a repassar os bytes como chegam. Quem conecta por https:// deixa de conseguir.");
      if (!confirm(message)) return;
      route.tls = enabling;
      await this.store.saveServiceSpec(spec, enabling ? t("HTTPS ligado") : t("HTTPS desligado"));
    },

    async deleteTcpPort(hostPort) {

      if (!confirm(t`Remover a porta TCP ${hostPort}?` + "\n\n" + t("A porta do host deixa de encaminhar para este serviço agora."))) return;
      const spec = this.tcpSpec();
      spec.tcp_ports = spec.tcp_ports.filter((route) => route.host_port !== hostPort);
      await this.store.saveServiceSpec(spec, t("porta removida"));
    },

    // "Sugerir portas": o que o container escuta, o que a imagem e o compose declaram, e a tabela do produto.
    async suggestPorts() {
      const serviceId = this.store.selectedServiceId;
      if (!serviceId) return;
      const response = await this.store.api.rpcChecked({ ServicePortSuggestions: { service_id: serviceId } });
      if (!response.ok || !response.value?.ServicePortSuggestions) {
        this.store.toastError(response.error || t("resposta inesperada do daemon"));
        return;
      }
      this.portSuggestions = response.value.ServicePortSuggestions.map((suggestion) => {
        const parts = [String(suggestion.port)];
        if (suggestion.label) parts.push(t(suggestion.label));
        if (suggestion.internal) parts.push(`(${t("interna")})`);
        else if ((suggestion.sources || []).includes("listening")) parts.push(`(${t("escutando agora")})`);
        return { port: suggestion.port, label: suggestion.label || "", text: parts.join(" "), internal: !!suggestion.internal };
      });
      if (!this.portSuggestions.length) this.store.toast(t("nenhuma outra porta encontrada no serviço"));
    },

    // Clicar numa sugestão preenche a porta do container (e o rótulo, se a porta tem nome).
    pickSuggestion(suggestion) {
      this.newTcpContainer = String(suggestion.port);
      if (suggestion.label) this.newTcpLabel = suggestion.label;
    },

    // ── Healthcheck ───────────────────────────────────────────────────
    healthcheckKind: "none", // "none" | "tcp" | "http" | "docker"
    healthcheckPath: "",
    healthcheckStatus: "200",
    healthcheckInterval: "5",
    healthcheckTimeout: "3",
    healthcheckRetries: "10",
    healthcheckStart: "5",

    /** Popula o form local a partir do spec atual — chamado ao abrir a aba
     * (o form é editável, não reativo direto ao spec, então precisa de um
     * ponto explícito de sincronização). */
    initHealthcheckForm() {
      const healthcheck = this.svc?.spec?.healthcheck;
      if (!healthcheck) return;
      if (typeof healthcheck.kind === "string") {
        this.healthcheckKind = healthcheck.kind === "DockerNative" ? "docker" : healthcheck.kind.toLowerCase();
      } else if (healthcheck.kind?.Http) {
        this.healthcheckKind = "http";
        this.healthcheckPath = healthcheck.kind.Http.path;
        this.healthcheckStatus = String(healthcheck.kind.Http.expected_status);
      }
      this.healthcheckInterval = String(healthcheck.interval_secs);
      this.healthcheckTimeout = String(healthcheck.timeout_secs);
      this.healthcheckRetries = String(healthcheck.retries);
      this.healthcheckStart = String(healthcheck.start_period_secs);
    },

    async saveHealthcheck() {
      let kind;
      if (this.healthcheckKind === "http") {
        kind = { Http: { path: this.healthcheckPath.trim() || "/", expected_status: Number(this.healthcheckStatus) || 200 } };
      } else if (this.healthcheckKind === "docker") {
        kind = "DockerNative";
      } else if (this.healthcheckKind === "tcp") {
        kind = "Tcp";
      } else {
        kind = "None";
      }
      const currentHealthcheck = this.svc.spec.healthcheck;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.healthcheck = {
        kind,
        interval_secs: Number(this.healthcheckInterval) || currentHealthcheck.interval_secs,
        timeout_secs: Number(this.healthcheckTimeout) || currentHealthcheck.timeout_secs,
        retries: Number(this.healthcheckRetries) || currentHealthcheck.retries,
        start_period_secs: Number(this.healthcheckStart) || currentHealthcheck.start_period_secs,
      };
      await this.store.saveServiceSpec(spec, t("healthcheck salvo"));
    },

    // ── Advanced ──────────────────────────────────────────────────────
    advancedReplicas: "1",
    advancedRunCommand: "",
    advancedAutostart: true,
    advancedRegistryAutoDeploy: false,
    advancedDependencyAddId: "",
    advancedLinkAddId: "",
    advancedLinkPrefix: "",
    advancedLinkResource: "",
    advancedLinkPublicRead: false,
    // Editar um vínculo (o service_id dele) em vez de adicionar; nomes trocados e o que não entregar.
    advancedLinkEditing: "",
    advancedLinkNames: { HOST: "", PORT: "", URL: "", BUCKET: "", DATABASE: "" },
    advancedLinkDeliver: { HOST: true, PORT: true, URL: true, BUCKET: true, DATABASE: true },
    advancedConsumerAddId: "",

    initAdvancedForm() {
      const spec = this.svc?.spec;
      if (!spec) return;
      this.advancedReplicas = String(spec.replicas || 1);
      this.advancedRunCommand = specCommandLine(spec);
      this.advancedAutostart = spec.autostart !== false;
      this.advancedRegistryAutoDeploy = spec.registry_auto_deploy === true;
      this.advancedDependencyAddId = "";
      this.linkFormReset();
      this.advancedConsumerAddId = "";
      this.advancedPreDeployCheckAddJobId = "";
      this.store.warmTargetsLoad();
    },

    async saveAdvanced() {
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      let replicas = Number(this.advancedReplicas) || 1;
      if (replicas < 1) replicas = 1;
      spec.replicas = Math.floor(replicas);
      const runCommand = this.advancedRunCommand.trim();
      // A linha intocada não regrava nada.
      if (runCommand !== specCommandLine(spec)) {
        const parts = splitCommandLine(runCommand);
        if (!parts) {
          this.store.toastError(t("aspas abertas e não fechadas no comando"));
          return;
        }
        const [program, ...args] = parts;
        spec.run_command = program || null;
        spec.run_args = args;
      }
      spec.autostart = this.advancedAutostart;
      spec.registry_auto_deploy = this.advancedRegistryAutoDeploy;
      await this.store.saveServiceSpec(spec, t("advanced salvo"));
    },

    // ── Dependências (spec.depends_on: ids de serviços do MESMO projeto) ───────
    // Efeito imediato (como a fila de pré-deploy): cada add/remove já salva. O daemon valida (sem ciclo,
    // só serviços do mesmo projeto) e a recusa aparece no toast.
    get projectServicesForDeps() {
      const projectId = this.svc?.spec?.project_id;
      return ((this.store.snap && this.store.snap.services) || [])
        .map((entry) => entry.service)
        .filter((service) => service.spec.project_id === projectId);
    },
    get dependencyRows() {
      const nameById = new Map(this.projectServicesForDeps.map((service) => [service.id, service.spec.name]));
      return (this.svc?.spec?.depends_on || []).map((dependencyId, index) => ({
        id: dependencyId,
        index: index + 1,
        name: nameById.get(dependencyId) || t`(serviço removido: ${dependencyId})`,
      }));
    },
    get dependencyOptions() {
      const already = new Set(this.svc?.spec?.depends_on || []);
      return this.projectServicesForDeps
        .filter((service) => service.id !== this.svc?.id && !already.has(service.id))
        .map((service) => ({ id: service.id, name: service.spec.name }));
    },
    async dependencyAdd() {
      const dependencyId = this.advancedDependencyAddId;
      if (!dependencyId) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.depends_on = [...(spec.depends_on || []).filter((existingId) => existingId !== dependencyId), dependencyId];
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("dependência adicionada"));
      if (saveServiceSpecResult.ok) this.advancedDependencyAddId = "";
    },
    async dependencyDelete(dependencyId) {
      if (!confirm(t("Remover dependência?") + "\n\n" + t("Este serviço deixa de esperar essa dependência subir antes dele."))) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.depends_on = (spec.depends_on || []).filter((existingId) => existingId !== dependencyId);
      await this.store.saveServiceSpec(spec, t("dependência removida"));
    },

    // ── Vínculos (spec.links): os serviços que este USA ─────────────────────
    // Ver docs/plano-recursos-e-vinculos.md. Candidatos de TODOS os projetos (snapshot): de outro
    // projeto, só banco compartilhado com a trava aceitando. Efeito imediato, como as dependências.
    get allServicesForLinks() {
      return ((this.store.snap && this.store.snap.services) || []).map((entry) => ({
        svc: entry.service,
        proj: entry.project_name || "",
      }));
    },
    linkEnvPrefix(name) {
      let prefix = String(name || "").replace(/[^A-Za-z0-9]/g, "_").toUpperCase();
      if (/^[0-9]/.test(prefix)) prefix = "_" + prefix;
      return prefix;
    },
    linkDisplayName(pair) {
      const name = pair.svc.spec.name;
      if (pair.svc.spec.project_id !== this.svc?.spec?.project_id) return t`${name} (projeto ${pair.proj})`;
      return name;
    },
    // Que recurso um provedor oferece (o mesmo de `domain::resource_kind`): "bucket", "database" ou null.
    resourceKind(product) {
      const p = String(product || "").toLowerCase();
      if (p === "rustfs" || p === "minio") return "bucket";
      if (["postgres", "postgresql", "mysql", "mariadb"].includes(p)) return "database";
      return null;
    },
    // O nome com que a variável `suffix` entra no container (o mesmo de `ServiceLink::env_name`):
    // trocado em `env_names` ("" = não entregar → null), senão prefixo + sufixo.
    linkEnvName(link, defaultPrefix, suffix) {
      const names = link.env_names || {};
      if (Object.prototype.hasOwnProperty.call(names, suffix)) return names[suffix] || null;
      return `${link.env_prefix || defaultPrefix}_${suffix}`;
    },
    // As variáveis digitadas no serviço e no projeto: nome → onde ("serviço"/"projeto"). Elas ganham
    // das do vínculo, então um nome entregue que está aqui não chega ao container.
    get typedEnvOrigins() {
      const origins = new Map();
      const projectId = this.svc?.spec?.project_id;
      const project = ((this.store.snap && this.store.snap.projects) || []).find((p) => p.id === projectId);
      for (const variable of project?.env_vars || []) origins.set(variable.key, t("projeto"));
      for (const variable of this.svc?.spec?.env_vars || []) origins.set(variable.key, t("serviço"));
      return origins;
    },
    linkShadowWarning(names) {
      const origins = this.typedEnvOrigins;
      const shadowed = names.filter((name) => origins.has(name)).map((name) => `${name} (${origins.get(name)})`);
      if (!shadowed.length) return "";
      return t("Já digitada, a digitada ganha: ") + shadowed.join(", ");
    },
    linkSuffixes(kind, hasResource) {
      const suffixes = ["HOST", "PORT", "URL"];
      if (hasResource && kind === "bucket") suffixes.push("BUCKET");
      if (hasResource && kind === "database") suffixes.push("DATABASE");
      return suffixes;
    },
    get linkRows() {
      const byId = new Map(this.allServicesForLinks.map((pair) => [pair.svc.id, pair]));
      return (this.svc?.spec?.links || []).map((link, index) => {
        const pair = byId.get(link.service_id);
        const defaultPrefix = this.linkEnvPrefix(pair ? pair.svc.spec.name : "");
        let name = pair ? this.linkDisplayName(pair) : t`(serviço removido: ${link.service_id})`;
        const kind = this.resourceKind(pair?.svc?.spec?.product);
        if (link.resource && kind === "bucket") {
          name += ` · bucket ${link.resource.name}` + (link.resource.public_read ? ` (${t("leitura pública")})` : "");
        } else if (link.resource && kind === "database") {
          name += ` · database ${link.resource.name}`;
        }
        const names = this.linkSuffixes(kind, !!link.resource)
          .map((suffix) => this.linkEnvName(link, defaultPrefix, suffix))
          .filter((envName) => envName);
        const vars = names.length ? names.join(" · ") : t("nenhuma variável");
        return { id: link.service_id, index: index + 1, name, vars, warning: this.linkShadowWarning(names) };
      });
    },
    // O formulário: uma linha por variável que o serviço escolhido entrega, com o nome padrão como dica.
    get linkNameRows() {
      const pair = this.allServicesForLinks.find((p) => p.svc.id === this.advancedLinkAddId);
      if (!pair) return [];
      const prefix = (this.advancedLinkPrefix || "").trim().toUpperCase() || this.linkEnvPrefix(pair.svc.spec.name);
      const kind = this.linkTargetKind;
      return this.linkSuffixes(kind, !!kind).map((suffix) => {
        const typed = (this.advancedLinkNames[suffix] || "").trim().toUpperCase();
        const deliver = this.advancedLinkDeliver[suffix];
        const effective = deliver ? typed || `${prefix}_${suffix}` : null;
        return {
          suffix,
          placeholder: `${prefix}_${suffix}`,
          warning: effective ? this.linkShadowWarning([effective]) : "",
        };
      });
    },
    get linkEditingName() {
      const pair = this.allServicesForLinks.find((p) => p.svc.id === this.advancedLinkEditing);
      return pair ? this.linkDisplayName(pair) : this.advancedLinkEditing;
    },
    linkFormReset() {
      this.advancedLinkEditing = "";
      this.advancedLinkAddId = "";
      this.advancedLinkPrefix = "";
      this.advancedLinkResource = "";
      this.advancedLinkPublicRead = false;
      this.advancedLinkNames = { HOST: "", PORT: "", URL: "", BUCKET: "", DATABASE: "" };
      this.advancedLinkDeliver = { HOST: true, PORT: true, URL: true, BUCKET: true, DATABASE: true };
    },
    // "Editar": carrega o vínculo no formulário; salvar substitui o vínculo inteiro.
    linkEdit(targetId) {
      const link = (this.svc?.spec?.links || []).find((existing) => existing.service_id === targetId);
      if (!link) return;
      this.linkFormReset();
      this.advancedLinkEditing = targetId;
      this.advancedLinkAddId = targetId;
      this.advancedLinkPrefix = link.env_prefix || "";
      this.advancedLinkResource = link.resource ? link.resource.name : "";
      this.advancedLinkPublicRead = !!(link.resource && link.resource.public_read);
      for (const [suffix, name] of Object.entries(link.env_names || {})) {
        if (!(suffix in this.advancedLinkNames)) continue;
        this.advancedLinkNames[suffix] = name || "";
        this.advancedLinkDeliver[suffix] = name !== "";
      }
    },
    // O que o serviço escolhido em "Vincular a" oferece: decide qual campo de recurso aparece.
    get linkTargetKind() {
      const pair = this.allServicesForLinks.find((p) => p.svc.id === this.advancedLinkAddId);
      return pair ? this.resourceKind(pair.svc.spec.product) : null;
    },
    linkTargetChanged() {
      this.advancedLinkResource = "";
      this.advancedLinkPublicRead = false;
      this.advancedLinkNames = { HOST: "", PORT: "", URL: "", BUCKET: "", DATABASE: "" };
      this.advancedLinkDeliver = { HOST: true, PORT: true, URL: true, BUCKET: true, DATABASE: true };
    },
    get linkOptions() {
      const already = new Set((this.svc?.spec?.links || []).map((link) => link.service_id));
      const projectId = this.svc?.spec?.project_id;
      return this.allServicesForLinks
        .filter((pair) => pair.svc.id !== this.svc?.id && !already.has(pair.svc.id))
        .filter((pair) => {
          if (pair.svc.spec.project_id === projectId) return true;
          const shared = pair.svc.spec.shared;
          return shared != null && shared.accept_links !== false;
        })
        .map((pair) => ({ id: pair.svc.id, name: this.linkDisplayName(pair) }));
    },
    get consumerRows() {
      return this.allServicesForLinks
        .filter((pair) => (pair.svc.spec.links || []).some((link) => link.service_id === this.svc?.id))
        .map((pair) => ({ id: pair.svc.id, name: this.linkDisplayName(pair) }));
    },
    get consumerOptions() {
      const projectId = this.svc?.spec?.project_id;
      const isShared = this.svc?.spec?.shared != null;
      return this.allServicesForLinks
        .filter((pair) => pair.svc.id !== this.svc?.id)
        .filter((pair) => !(pair.svc.spec.links || []).some((link) => link.service_id === this.svc?.id))
        .filter((pair) => pair.svc.spec.project_id === projectId || isShared)
        .map((pair) => ({ id: pair.svc.id, name: this.linkDisplayName(pair) }));
    },
    get isSharedServer() {
      return this.svc?.spec?.shared != null;
    },
    get acceptLinks() {
      return this.svc?.spec?.shared?.accept_links !== false;
    },
    async linkAdd() {
      const targetId = this.advancedLinkAddId;
      if (!targetId) return;
      const prefix = (this.advancedLinkPrefix || "").trim().toUpperCase();
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      const link = { service_id: targetId };
      if (prefix) link.env_prefix = prefix;
      // Recurso (Fase 2): o daemon valida o nome e cria no próximo deploy.
      const kind = this.linkTargetKind;
      const resourceName = kind ? (this.advancedLinkResource || "").trim().toLowerCase() : "";
      if (resourceName) link.resource = { name: resourceName, public_read: kind === "bucket" && !!this.advancedLinkPublicRead };
      // Nomes trocados: só os que a pessoa mexeu (em branco + entregar = o padrão, fica fora do mapa).
      const envNames = {};
      for (const row of this.linkNameRows) {
        const typed = (this.advancedLinkNames[row.suffix] || "").trim().toUpperCase();
        if (!this.advancedLinkDeliver[row.suffix]) envNames[row.suffix] = "";
        else if (typed) envNames[row.suffix] = typed;
      }
      if (Object.keys(envNames).length) link.env_names = envNames;
      // Editar mantém a posição do vínculo na lista; adicionar põe no fim.
      const links = spec.links || [];
      const position = links.findIndex((existing) => existing.service_id === targetId);
      if (position >= 0) links[position] = link;
      else links.push(link);
      spec.links = links;
      const result = await this.store.saveServiceSpec(spec, this.advancedLinkEditing ? t("vínculo salvo") : t("vínculo adicionado"));
      if (result.ok) this.linkFormReset();
    },
    async linkDelete(targetId) {
      if (!confirm(t("Desfazer o vínculo?") + "\n\n" + t("Este serviço deixa de esperar o outro subir e, no próximo deploy, deixa de receber as variáveis de conexão dele. As variáveis que você digitou continuam."))) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.links = (spec.links || []).filter((link) => link.service_id !== targetId);
      await this.store.saveServiceSpec(spec, t("vínculo desfeito"));
    },
    // "Quem usa este serviço": grava no serviço consumidor.
    async updateOtherSpec(otherId, mutate, okMessage) {
      const getResponse = await this.store.api.rpcChecked({ ServiceGet: { id: otherId } });
      if (!getResponse.ok || !getResponse.value?.Service) {
        this.store.toastError(t("erro ao carregar o serviço"));
        return getResponse;
      }
      const spec = getResponse.value.Service.spec;
      mutate(spec);
      const updateResponse = await this.store.api.rpcChecked({ ServiceUpdate: { id: otherId, spec } });
      if (updateResponse.ok) {
        this.store.toastOk(okMessage);
        await this.store.refreshNow();
        await this.store.fetchServiceDetail(this.svc.id);
      } else {
        this.store.toastError("erro: " + updateResponse.error);
      }
      return updateResponse;
    },
    async consumerAdd() {
      const consumerId = this.advancedConsumerAddId;
      const selfId = this.svc?.id;
      if (!consumerId || !selfId) return;
      const result = await this.updateOtherSpec(
        consumerId,
        (spec) => {
          spec.links = [...(spec.links || []).filter((link) => link.service_id !== selfId), { service_id: selfId }];
        },
        t("vínculo adicionado")
      );
      if (result.ok) this.advancedConsumerAddId = "";
    },
    async consumerDelete(consumerId) {
      const selfId = this.svc?.id;
      if (!confirm(t("Desfazer o vínculo?") + "\n\n" + t("O outro serviço deixa de esperar este subir e, no próximo deploy, deixa de receber as variáveis de conexão dele. As variáveis que foram digitadas lá continuam."))) return;
      await this.updateOtherSpec(
        consumerId,
        (spec) => {
          spec.links = (spec.links || []).filter((link) => link.service_id !== selfId);
        },
        t("vínculo desfeito")
      );
    },
    async toggleAcceptLinks(accept) {
      if (!this.isSharedServer) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.shared = { ...(spec.shared || {}), accept_links: !!accept };
      await this.store.saveServiceSpec(spec, t("salvo"));
    },

    // ── Fila de pré-deploy check ────────────────────────────────────────
    // Efeito imediato (como Domains), não passa pelo Save acima — cada
    // add/remove/reorder já salva na hora. Ver docs/arquivo/plano-pre-deploy-gate.md.

    // Fila efetiva de ids: `pre_deploy_job_ids` quando não vazia, senão cai
    // no `pre_deploy_job_id` legado (retrocompat) — mesmo idioma de
    // `ServiceSpec::pre_deploy_checks` no lado Rust.
    get preDeployQueueIds() {
      const spec = this.svc?.spec;
      if (!spec) return [];
      if (spec.pre_deploy_job_ids && spec.pre_deploy_job_ids.length > 0) {
        return spec.pre_deploy_job_ids;
      }
      if (spec.pre_deploy_job_id) return [spec.pre_deploy_job_id];
      return [];
    },

    // Fila com nome resolvido a partir dos Jobs do projeto (vem do snapshot
    // já em memória, mesmo padrão de `servicesFiltered` em schedules.js). Um
    // job apagado por fora mas ainda referenciado aparece com rótulo
    // "(job removido)" em vez de sumir, pra dar pra removê-lo da fila.
    /** Jobs que têm este serviço como gatilho e não estão na fila de pré-deploy. */
    get linkedJobs() {
      const queued = new Set(this.preDeployQueueIds);
      const list = (this.store.snap?.jobs || []).filter(
        (item) => item.job.trigger_service_id === this.store.selectedServiceId && !queued.has(item.job.id),
      );
      return jobSummaryRows(list, "", this.store.jobsInflight);
    },
    get preDeployChecks() {
      const byId = new Map(
        (this.store.snap?.jobs || []).map((job) => [job.job.id, job.job.name])
      );
      return this.preDeployQueueIds.map((preDeployQueueId, index) => ({
        id: preDeployQueueId,
        index: index + 1,
        name: byId.get(preDeployQueueId) || t`(job removido: ${preDeployQueueId})`,
      }));
    },

    // Jobs do projeto que AINDA NÃO estão na fila — opções do seletor
    // "adicionar à fila" (evita duplicar o mesmo job na sequência).
    get preDeployAvailableJobs() {
      const projectId = this.svc?.spec?.project_id;
      if (!projectId) return [];
      const inQueue = new Set(this.preDeployQueueIds);
      return (this.store.snap?.jobs || [])
        .filter((job) => job.job.project_id === projectId && !inQueue.has(job.job.id))
        .map((job) => ({ id: job.job.id, name: job.job.name }));
    },

    advancedPreDeployCheckAddJobId: "",

    async preDeployCheckAdd() {
      const jobId = this.advancedPreDeployCheckAddJobId;
      if (!jobId) return;
      const jobIds = this.preDeployQueueIds.slice();
      if (!jobIds.includes(jobId)) jobIds.push(jobId);
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.pre_deploy_job_ids = jobIds;
      spec.pre_deploy_job_id = null;
      const saveServiceSpecResult = await this.store.saveServiceSpec(spec, t("check adicionado à fila"));
      if (saveServiceSpecResult.ok) this.advancedPreDeployCheckAddJobId = "";
    },

    async preDeployCheckDelete(jobId) {

      if (!confirm(t("Remover o check da fila?") + "\n\n" + t("O job deixa de rodar antes de cada deploy deste serviço. O job em si não é apagado."))) return;
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.pre_deploy_job_ids = this.preDeployQueueIds.filter((preDeployQueueId) => preDeployQueueId !== jobId);
      spec.pre_deploy_job_id = null;
      await this.store.saveServiceSpec(spec, t("check removido da fila"));
    },

    // Sem drag-and-drop na web UI (sem lib de DnD): reordena com botões
    // mover-pra-cima/baixo — mesmo resultado final do arraste na GUI iced.
    async preDeployCheckMove(jobId, delta) {
      const jobIds = this.preDeployQueueIds.slice();
      const fromIndex = jobIds.indexOf(jobId);
      const toIndex = fromIndex + delta;
      if (fromIndex < 0 || toIndex < 0 || toIndex >= jobIds.length) return;
      [jobIds[fromIndex], jobIds[toIndex]] = [jobIds[toIndex], jobIds[fromIndex]];
      const spec = JSON.parse(JSON.stringify(this.svc.spec));
      spec.pre_deploy_job_ids = jobIds;
      spec.pre_deploy_job_id = null;
      await this.store.saveServiceSpec(spec, t("fila reordenada"));
    },

    get deployments() {
      const releaseByDeployment = new Map(
        (this.store.serviceReleases || []).map((release) => [release.deployment_id, release]),
      );
      return (this.store.serviceDeployments || []).map((serviceDeployment) => {
        const [label, kind] = stateLabelKind(serviceDeployment.state);
        const release = releaseByDeployment.get(serviceDeployment.id);
        return {
          releaseId: release?.id || null,
          releaseLabel: release ? "v" + release.number : "",
          releaseIsCurrent: !!release?.is_current,
          releaseRestoredLabel: release?.restored_from_number
            ? t`volta da v${release.restored_from_number}` : "",
          releaseCanRollback: !!release && !release.is_current && release.image_status !== "Missing",
          releaseImageMissing: release?.image_status === "Missing",
          id: serviceDeployment.id,
          image: serviceDeployment.image,
          stateLabel: label,
          stateKind: kind,
          duration: formatDuration(serviceDeployment),
          start: dateDayMonthHourMinuteSecond(serviceDeployment.started_at),
          terminal: deployStateTerminal(serviceDeployment.state),
        };
      });
    },

    async viewBuildLog(deploymentId) {
      const getBuildLogsResponse = await this.store.api.rpc({ GetBuildLogs: { deployment_id: deploymentId } });
      if (getBuildLogsResponse.ok && getBuildLogsResponse.value?.BuildLogs) {
        // `docker build` também manda cores ANSI — mesmo tratamento dos logs
        // de runtime (ver app.js::cleanLogEntry).
        this.buildLogText = getBuildLogsResponse.value.BuildLogs.map((buildLog) => stripAnsi(buildLog.line)).join("\n");
        this.buildLogFor = deploymentId;
      }
    },
    closeBuildLog() {
      this.buildLogFor = null;
      this.buildLogText = "";
    },

    async abortDeployment(deploymentId) {
      await this.store.deployAbort(deploymentId);
    },
    async removeDeployment(deploymentId) {
      await this.store.deleteDeployment(deploymentId);
    },
    /** As mudanças da janela "Comparar", agrupadas como a tela mostra. */
    get releaseDiffGroups() {
      const opened = this.store.releaseDiff;
      if (!opened) return [];
      const titles = {
        image: t("Imagem"),
        service: t("Configuração do serviço"),
        service_env: t("Variáveis do serviço"),
        project_env: t("Variáveis do projeto (não voltam)"),
      };
      return ["image", "service", "service_env", "project_env"]
        .map((scope) => ({
          scope,
          title: titles[scope],
          changes: opened.diff.changes
            .filter((change) => change.scope === scope)
            .map((change) => ({
              key: scope + ":" + change.field,
              field: change.field,
              before: change.before ?? t("(não existia)"),
              after: change.after ?? t("(removida)"),
            })),
        }))
        .filter((group) => group.changes.length > 0);
    },
    get releaseDiffTitle() {
      const opened = this.store.releaseDiff;
      if (!opened) return "";
      return t`Atual → v${opened.release?.number ?? "?"}`;
    },
    get releaseDiffCanRollback() {
      const release = this.store.releaseDiff?.release;
      return !!release && !release.is_current && release.image_status !== "Missing";
    },

    async compareRelease(releaseId) {
      return this.store.releaseCompare(releaseId);
    },
    async rollbackRelease(releaseId) {
      return this.store.releaseRollback(releaseId);
    },
  }));
});
