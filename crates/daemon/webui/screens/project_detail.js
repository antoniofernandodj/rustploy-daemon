// screens/project_detail.js — projeto aberto (view=project_services no
// client iced): sub-abas Serviços/Variáveis/Secrets/Jobs. Porta de
// format.service_rows, o cabeçalho editável e as sub-abas env/secrets/jobs de
// shell.gv + handlers/projects.luau (aba "Jobs" filtra `snap.jobs` pelo
// projeto aberto — mesma lógica de stream.luau::update_open_project). O
// wizard "novo job" acionado pelo botão desta aba é o mesmo modal global do
// store (app.js), compartilhado com a tela "Schedules".
import {
  serviceStatusLabelKind,
  serviceWarmLabel,
  dotenvFromVars,
  parseDotenv,
  dotenvErrorsMessage,
  confirmEnvKey,
  envRowsWithComments,
  envValueFromDraft,
  jobSummaryRows,
  formatBytes,
  warmReasonText,
  isReservedProjectName,
  reservedProjectNameError,
} from "../format.js";
import { t } from "../i18n.js";
import { envRowEditor } from "../env_rows.js";

/** Primeira linha não vazia da descrição do serviço, cortada para caber no card.
 * Porta de format/dashboard.luau::description_first_line. */
function descriptionFirstLine(description) {
  const line = (description || "").split("\n").map((text) => text.trim()).find((text) => text !== "") || "";
  const chars = Array.from(line);
  return chars.length > 90 ? chars.slice(0, 90).join("") + "…" : line;
}

/** Descrição inteira, aparada: o que o popover do card mostra. */
function descriptionWhole(description) {
  return (description || "").trim();
}

/** Container "primário" de um serviço pra exibir no card: o live, senão o
 * primeiro em execução, senão o primeiro da lista. `extra` é "+N" quando há
 * mais de um container. Porta de format/dashboard.luau::primary_container. */
function primaryContainer(service) {
  const list = service.containers || [];
  if (list.length === 0) return { name: "—", id: "", idFull: "", nameFull: "", extra: "" };
  let chosen = list[0];
  for (const item of list) {
    if (service.live_container_id && item.id === service.live_container_id) {
      chosen = item;
      break;
    }
    if (item.state === "running" && chosen.state !== "running") chosen = item;
  }
  const extra = list.length > 1 ? `+${list.length - 1}` : "";
  return {
    name: chosen.name || "—",
    nameFull: chosen.name || "",
    id: (chosen.id || "").slice(0, 12),
    idFull: chosen.id || "",
    extra,
  };
}

/** O que a tela diz quando um par não tem botão (ou o que o botão vai fazer). */
function environmentNoteLabel(note) {
  switch (note) {
    case "compose": return t("Stack Compose: não há uma imagem só para levar. Faça o deploy em cada ambiente.");
    case "no_release_anywhere": return t("Nenhum dos dois lados tem uma release no ar. Faça um deploy em um deles.");
    case "no_release_in_origin": return t("A origem não tem uma release no ar: só dá para promover daqui para lá.");
    case "no_release_here": return t("Este ambiente ainda não tem deploy: traga a versão da origem ou faça um deploy.");
    case "running_without_release": return t("No ar desde antes das releases: ao levar, a imagem que está rodando vira a release.");
    default: return "";
  }
}

/** O card de serviço, o mesmo na tela de um projeto e na Infra. */
export function serviceCardView(store, entry) {
  const metricsById = store.metricsById || {};
  const warmById = store.serviceWarmById || {};

          const service = entry.service;
          const [label, kind] = serviceStatusLabelKind(service.status);
          const metricsPoint = metricsById[service.id];
          const container = primaryContainer(service);
          const warm = warmById[service.id];
          const [warmLabel, warmKind] = serviceWarmLabel(warm);
          return {
            hasWarm: !!warm,
            warmLabel,
            warmKind,
            warmReason: warmReasonText(warm?.reason),
            id: service.id,
            name: service.spec.name,
            description: descriptionFirstLine(service.spec.description),
            // Clique na linha cortada abre um popover com o texto inteiro (como o card de projeto).
            descriptionWhole: descriptionWhole(service.spec.description),
            descriptionTruncated: descriptionFirstLine(service.spec.description) !== descriptionWhole(service.spec.description),
            port: service.spec.port,
            statusLabel: label,
            statusKind: kind,
            cpu: metricsPoint ? `${(metricsPoint.cpu_percent || 0).toFixed(1)}%` : "—",
            mem: metricsPoint ? formatBytes(metricsPoint.mem_used_bytes) : "—",
            containerName: container.name,
            containerId: container.id,
            containerNameFull: container.nameFull,
            containerIdFull: container.idFull,
            containerExtra: container.extra,
          };
}

document.addEventListener("alpine:init", () => {
  Alpine.data("projectDetail", () => ({
    get store() {
      return Alpine.store("app");
    },
    editing: false,
    editName: "",
    editDescription: "",
    projectTab: "services", // "services" | "env" | "secrets" | "jobs" | "environments" | "databases"
    descriptionOpenId: null, // card de serviço com o popover da descrição aberto
    environments: [], // EnvironmentList de um projeto de origem
    environmentComparison: null, // EnvironmentCompare de um ambiente
    destroyEnvironment: null, // painel "Destruir ambiente": { projectId, name, typed, deleteVolumes }
    newEnvironmentName: "",
    // Valores de secret que o usuário pediu para ver (SecretReveal). Só em memória; some ao trocar de projeto.
    revealedSecrets: {},
    // Linha de variável editável no lugar, com OK + confirmação (env_rows.js). Uma variável do
    // projeto só enxerga os secrets do projeto.
    ...envRowEditor({
      scope() {
        return { project_id: this.store.selectedProjectId };
      },
      secretOptions() {
        return this.secrets.map((secret) => ({ name: secret.name, label: secret.name }));
      },
      async afterSave() {
        await this.store.refreshNow();
      },
    }),
    init() {
      // A aba pedida por quem abriu o projeto (`openProject(id, aba)`).
      this.$watch(() => this.store.requestedProjectTab, () => this.takeRequestedTab());
      this.takeRequestedTab();
      this.$watch(
        () => this.store.selectedProjectId,
        () => {
          this.revealedSecrets = {};
          this.environments = [];
          this.environmentComparison = null;
          if (this.projectTab === "environments") this.loadEnvironments();
          this.projectDatabaseUrl = "";
          this.cancelProjectDatabaseEdit();
          this.loadProjectDatabases();
        }
      );
      this.loadProjectDatabases();
      // Nome/descrição do cabeçalho seguem o snapshot (exceto durante a edição).
      this.$watch(
        () => {
          const project = this.project;
          return project ? `${project.id}\u0000${project.name}\u0000${project.description || ""}` : "";
        },
        () => this.syncTitleFields()
      );
      this.syncTitleFields();
    },

    takeRequestedTab() {
      const tab = this.store.requestedProjectTab;
      if (!tab) return;
      this.store.requestedProjectTab = "";
      this.projectTab = tab;
    },

    // ── Aba "Bancos compartilhados" (docs/plano-banco-compartilhado-na-tela-do-projeto.md) ──
    // O database gerenciado é do PROJETO (a env var é do projeto), por isso o lado de quem usa
    // mora aqui e não no serviço. Mesmos comandos da aba Databases do servidor.
    projectDatabases: [],
    projectDatabaseUrl: "",
    projectDatabaseLabel: "",
    projectDatabaseForm: { server: "", name: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false },
    projectDatabaseEdit: { id: "", label: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false },
    projectDatabaseServerLabel(serverId) {
      const entry = ((this.store.snap && this.store.snap.services) || []).find((item) => item.service.id === serverId);
      return entry ? `${entry.service.spec.name} · ${entry.project_name || ""}` : serverId;
    },
    // Servidores compartilhados de qualquer projeto (o snapshot traz o spec de todos).
    get projectSharedServers() {
      return ((this.store.snap && this.store.snap.services) || [])
        .filter((entry) => entry.service.spec.shared != null)
        .map((entry) => ({ id: entry.service.id, name: this.projectDatabaseServerLabel(entry.service.id) }));
    },
    async openDatabasesTab() {
      this.projectTab = "databases";
      await this.loadProjectDatabases();
    },
    async loadProjectDatabases() {
      const projectId = this.store.selectedProjectId;
      if (!projectId || !this.store.api) {
        this.projectDatabases = [];
        return;
      }
      const response = await this.store.api.rpc("ManagedDatabaseListAll");
      const blank = (value) => (value === null || value === undefined ? "" : String(value));
      this.projectDatabases = (response.ok ? response.value?.ManagedDatabases || [] : [])
        .filter((database) => database.project_id === projectId)
        .map((database) => ({
          id: database.id,
          name: database.name,
          server: this.projectDatabaseServerLabel(database.server_service_id),
          envVar: database.env_var,
          url: database.connection_url,
          limit: blank(database.connection_limit),
          timeout: blank(database.statement_timeout_ms),
        }));
    },
    showProjectDatabase(database) {
      this.projectDatabaseUrl = database.url;
      this.projectDatabaseLabel = `${database.name} → ${database.envVar}`;
    },
    async copyProjectDatabaseUrl() {
      try {
        await navigator.clipboard.writeText(this.projectDatabaseUrl || "");
        this.store.toastOk(t("Copiado"));
      } catch {
        this.store.toastError(t("não foi possível copiar"));
      }
    },
    editProjectDatabase(database) {
      this.projectDatabaseEdit = {
        id: database.id,
        label: database.name,
        env: database.envVar,
        limit: database.limit,
        timeout: database.timeout,
        overwrite: false,
        skipEnv: false,
      };
    },
    cancelProjectDatabaseEdit() {
      this.projectDatabaseEdit = { id: "", label: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false };
    },
    async saveProjectDatabaseEdit() {
      const form = this.projectDatabaseEdit;
      if (!form.id) return;
      const toNumberOrNull = (value) => (String(value).trim() === "" ? null : Number(value));
      const response = await this.store.api.rpcChecked({
        ManagedDatabaseUpdate: {
          id: form.id,
          env_var: form.env.trim(),
          overwrite_env: !!form.overwrite,
          skip_env: !!form.skipEnv,
          connection_limit: toNumberOrNull(form.limit),
          statement_timeout_ms: toNumberOrNull(form.timeout),
        },
      });
      if (!response.ok) {
        this.store.toastError(response.error);
        return;
      }
      this.store.toastOk(t("Database atualizado"));
      this.cancelProjectDatabaseEdit();
      await this.loadProjectDatabases();
    },
    async useProjectDatabase() {
      const form = this.projectDatabaseForm;
      if (!form.server || !form.name.trim()) {
        this.store.toastError(t("Escolha o servidor e o nome do database"));
        return;
      }
      const toNumberOrNull = (value) => (String(value).trim() === "" ? null : Number(value));
      const response = await this.store.api.rpcChecked({
        ManagedDatabaseCreate: {
          server_service_id: form.server,
          project_id: this.store.selectedProjectId,
          name: form.name.trim(),
          env_var: form.env.trim(),
          overwrite_env: !!form.overwrite,
          skip_env: !!form.skipEnv,
          connection_limit: toNumberOrNull(form.limit),
          statement_timeout_ms: toNumberOrNull(form.timeout),
        },
      });
      if (!response.ok) {
        this.store.toastError(response.error);
        return;
      }
      this.store.toastOk(t("Database criado"));
      this.projectDatabaseForm = { server: "", name: "", env: "", limit: "", timeout: "", overwrite: false, skipEnv: false };
      await this.loadProjectDatabases();
    },
    async deleteProjectDatabase(database) {
      if (!confirm(t("Remover o database e o usuário do servidor, com todos os dados? Irreversível."))) return;
      const response = await this.store.api.rpcChecked({ ManagedDatabaseDelete: { id: database.id } });
      if (!response.ok) {
        this.store.toastError(response.error);
        return;
      }
      this.projectDatabaseUrl = "";
      this.cancelProjectDatabaseEdit();
      await this.loadProjectDatabases();
    },

    async openEnvironmentsTab() {
      this.projectTab = "environments";
      await this.loadEnvironments();
    },

    async loadEnvironments() {
      const project = this.project;
      if (!project) return;
      if (project.environment) {
        const environmentCompareResponse = await this.store.api.rpc({ EnvironmentCompare: { project_id: project.id } });
        this.environmentComparison = (environmentCompareResponse.ok && environmentCompareResponse.value?.EnvironmentComparison) || null;
        if (!environmentCompareResponse.ok) this.store.toastError("erro: " + environmentCompareResponse.error);
      } else {
        const environmentListResponse = await this.store.api.rpc({ EnvironmentList: { project_id: project.id } });
        this.environments = (environmentListResponse.ok && environmentListResponse.value?.Environments) || [];
      }
      return null;
    },

    async createEnvironment() {
      const name = this.newEnvironmentName.trim();
      if (!name || !this.project) return;
      const environmentCreateResponse = await this.store.api.rpcChecked({
        EnvironmentCreate: { project_id: this.project.id, name },
      });
      this.store.toastResult(environmentCreateResponse, t`ambiente ${name} criado`);
      if (environmentCreateResponse.ok) {
        this.newEnvironmentName = "";
        await this.store.refreshNow();
        await this.loadEnvironments();
      }
      return environmentCreateResponse;
    },

    /** Promover / Trazer: o deploy da mesma imagem do outro lado, sem build e sem mudar a
     * configuração do destino. Pede confirmação (troca o que está no ar). */
    async promoteEnvironment(fromServiceId, toServiceId, pair, direction) {
      const comparison = this.environmentComparison;
      const fromNumber = direction === "origin" ? pair.environment_release_number : pair.origin_release_number;
      const target = direction === "origin" ? comparison.origin_project_name : this.project.name;
      // Sem número: o lado de origem está no ar desde antes das releases.
      const version = fromNumber ? "v" + fromNumber : t("versão no ar");
      const message = t`Levar a ${version} de ${pair.service_name} para ${target}?`
        + "\n\n" + t("O destino faz o deploy da mesma imagem, sem build. A configuração dele (variáveis, réplicas, domínios) não muda.");
      if (!confirm(message)) return;
      const environmentPromoteResponse = await this.store.api.rpcChecked({
        EnvironmentPromote: { from_service_id: fromServiceId, to_service_id: toServiceId },
      });
      this.store.toastResult(environmentPromoteResponse, t`deploy de ${pair.service_name} iniciado`);
      if (environmentPromoteResponse.ok) await this.store.refreshNow();
      return environmentPromoteResponse;
    },

    openDestroyEnvironment(projectId, name) {
      this.destroyEnvironment = { projectId, name, typed: "", deleteVolumes: false };
    },

    /** Destruir ambiente: o nome digitado é a confirmação; o daemon confere de novo. */
    async confirmDestroyEnvironment() {
      const destroy = this.destroyEnvironment;
      if (!destroy) return;
      if (destroy.typed.trim() !== destroy.name) {
        this.store.toastError(t`Digite o nome do ambiente (${destroy.name}) para confirmar.`);
        return;
      }
      const destroyedHere = this.project && this.project.id === destroy.projectId;
      const originId = destroyedHere && this.project.environment ? this.project.environment.origin_project_id : "";
      const environmentDestroyResponse = await this.store.api.rpcChecked({
        EnvironmentDestroy: { project_id: destroy.projectId, confirm_name: destroy.typed.trim(), delete_volumes: destroy.deleteVolumes },
      });
      this.store.toastResult(environmentDestroyResponse, t`ambiente ${destroy.name} destruído`);
      if (!environmentDestroyResponse.ok) return environmentDestroyResponse;
      this.destroyEnvironment = null;
      await this.store.refreshNow();
      if (originId) this.store.openProject(originId);
      else await this.loadEnvironments();
      return environmentDestroyResponse;
    },

    get environmentCompareTitle() {
      const comparison = this.environmentComparison;
      const project = this.project;
      if (!project || !project.environment) return "";
      return t`Ambiente ${project.environment.name}, comparado com ${comparison ? comparison.origin_project_name : "…"}`;
    },

    get environmentPairs() {
      const comparison = this.environmentComparison;
      if (!comparison) return [];
      const releaseLabel = (number) => (number ? "v" + number : "—");
      return comparison.services.map((pair) => ({
        ...pair,
        releasesLabel: t`origem ${releaseLabel(pair.origin_release_number)} · aqui ${releaseLabel(pair.environment_release_number)}`,
        // "imagens diferentes" só quando os dois lados têm imagem.
        imageLabel: pair.same_image ? t("mesma imagem")
          : (pair.origin_release_number && pair.environment_release_number) ? t("imagens diferentes")
          : "",
        noteLabel: environmentNoteLabel(pair.note),
        changeRows: pair.changes.map((change) => ({
          key: change.scope + ":" + change.field,
          text: change.field + ": " + (change.before ?? "—") + " → " + (change.after ?? "—"),
        })),
      }));
    },

    get environmentProjectEnvRows() {
      const comparison = this.environmentComparison;
      if (!comparison) return [];
      return comparison.project_env_changes.map((change) => ({
        key: change.field,
        text: change.field + ": " + (change.before ?? "—") + " → " + (change.after ?? "—"),
      }));
    },

    get environmentOnlyLabel() {
      const comparison = this.environmentComparison;
      if (!comparison) return "";
      const parts = [];
      if (comparison.only_in_origin.length) parts.push(t`só na origem: ${comparison.only_in_origin.join(", ")}`);
      if (comparison.only_in_environment.length) parts.push(t`só aqui: ${comparison.only_in_environment.join(", ")}`);
      return parts.join(" · ");
    },

    get project() {
      const store = this.store;
      return ((store.snap && store.snap.projects) || []).find((project) => project.id === store.selectedProjectId) || null;
    },

    get services() {
      const store = this.store;
      return ((store.snap && store.snap.services) || [])
        .filter((entry) => entry.service.spec.project_id === store.selectedProjectId)
        .map((entry) => serviceCardView(store, entry));
    },

    get canDelete() {
      return this.services.length === 0;
    },

    // ── Jobs do projeto ──────────────────────────────────────────────
    get jobs() {
      const projectId = this.store.selectedProjectId;
      const list = (this.store.snap?.jobs || []).filter((job) => job.job.project_id === projectId);
      return jobSummaryRows(list, "", this.store.jobsInflight);
    },

    // ── Nome e descrição editados no lugar (cabeçalho) ───────────────
    // Porta de handlers/projects.luau::project_title_change: os dois são
    // inputs disfarçados de texto, sem botão. Cada tecla reinicia o timer de
    // gravação (0,5 s depois da última) e o do aviso ("Projeto salvo" só sai
    // depois de 2 s sem nova gravação). Enquanto há texto não gravado
    // (`titlePending`) ou o campo está em foco, o snapshot não sobrescreve.
    titlePending: false,
    titleFocused: false,
    titleSaveTimer: null,
    titleToastTimer: null,
    titleProjectId: null,

    /** Ressincroniza os campos com o servidor (troca de projeto ou snapshot novo). */
    syncTitleFields() {
      const project = this.project;
      const projectId = project ? project.id : null;
      if (projectId !== this.titleProjectId) {
        this.titleProjectId = projectId;
        clearTimeout(this.titleSaveTimer);
        this.titlePending = false;
      } else if (this.titlePending || this.titleFocused) {
        return;
      }
      this.editName = project ? project.name : "";
      this.editDescription = project ? project.description || "" : "";
    },
    titleInput() {
      this.titlePending = true;
      clearTimeout(this.titleSaveTimer);
      this.titleSaveTimer = setTimeout(() => this.titleSave(), 500);
    },
    titleBlur() {
      this.titleFocused = false;
      if (!this.titlePending) this.syncTitleFields();
    },
    async titleSave() {
      const project = this.project;
      const name = this.editName.trim();
      const description = this.editDescription.trim();
      // Saiu do projeto, nome vazio (nunca é gravado; volta ao nome real) ou nada mudou.
      if (!project || project.id !== this.titleProjectId || !name ||
          (name === project.name && description === (project.description || ""))) {
        this.titlePending = false;
        if (!this.titleFocused) this.syncTitleFields();
        return;
      }
      const response = isReservedProjectName(name) &&
          !(project.infra_host || isReservedProjectName(project.name))
        ? { ok: false, error: reservedProjectNameError(name) }
        : await this.store.api.rpcChecked({
          ProjectUpdate: { id: project.id, name, description: description || null },
        });
      this.titlePending = false;
      if (response.ok) {
        // Atualiza o snapshot local na hora: a lista de projetos e o "‹ Projeto" do serviço acompanham.
        project.name = name;
        project.description = description || null;
        clearTimeout(this.titleToastTimer);
        this.titleToastTimer = setTimeout(() => this.store.toastOk(t("Projeto salvo")), 2000);
      } else {
        this.store.toastError(String(response.error));
      }
    },

    // (legado: o botão "Editar projeto" + modal foi trocado pelo título
    // editável acima, como na GUI; mantido por referência.)
    // startEdit() {
    //   const project = this.project;
    //   if (!project) return;
    //   this.editName = project.name;
    //   this.editDescription = project.description || "";
    //   this.editing = true;
    // },
    // cancelEdit() {
    //   this.editing = false;
    // },
    // async saveEdit() {
    //   const updateProjectResult = await this.store.updateProject(this.store.selectedProjectId, this.editName, this.editDescription);
    //   if (updateProjectResult.ok) this.editing = false;
    // },

    // ── Variáveis do projeto ─────────────────────────────────────────
    newEnvKey: "",
    newEnvValue: "",
    envTextOpen: false,
    envText: "",

    get envVars() {
      const project = this.project;
      if (!project) return [];
      return envRowsWithComments(project.env_vars, project.env_comments);
    },

    // Modo "usar secret" (porta de handlers/secrets.luau::project_env_secret_toggle):
    // o campo valor passa a carregar o NOME de um secret do projeto.
    newEnvIsSecret: false,
    toggleEnvSecretMode() {
      this.newEnvIsSecret = !this.newEnvIsSecret;
      this.newEnvValue = "";
    },
    // Os chips de secret saíram em 2026-11-16: o "usar secret" agora mostra uma lista (select).
    // /** Chip de um secret: liga o modo secret e preenche (a chave também, se vazia). */
    // useSecret(name) {
    //   this.newEnvIsSecret = true;
    //   this.newEnvValue = name;
    //   if (!this.newEnvKey.trim()) this.newEnvKey = name;
    // },
    async addEnvVar() {
      const key = this.newEnvKey.trim();
      if (!key) {
        this.store.toastWarn(t("Informe a chave"));
        return;
      }
      if (!confirmEnvKey(this.store, key, this.project.env_vars)) return;
      // Duas formas de virar referência de secret, como na GUI (projects.luau::project_env_add):
      // o modo "usar secret" ligado, ou `<secret:NOME>`/`secret:NOME` digitado no valor.
      if (this.newEnvIsSecret && !this.newEnvValue.trim()) {
        this.store.toastWarn(t("escolha um secret"));
        return;
      }
      const project = this.project;
      const vars = (project.env_vars || []).filter((envVar) => envVar.key !== key);
      vars.push({ key, value: envValueFromDraft(this.newEnvValue, this.newEnvIsSecret) });
      const saveProjectEnvResult = await this.store.saveProjectEnv(vars, project.env_comments || []);
      if (saveProjectEnvResult.ok) {
        this.newEnvKey = "";
        this.newEnvValue = "";
        this.newEnvIsSecret = false;
      }
    },
    async deleteEnvVar(key) {
      if (!confirm(t`Remover a variável "${key}" do projeto? Os serviços e jobs deixam de herdá-la.`)) return;
      const project = this.project;
      const vars = (project.env_vars || []).filter((envVar) => envVar.key !== key);
      const comments = (project.env_comments || []).filter((envComment) => envComment.before_key !== key);
      await this.store.saveProjectEnv(vars, comments);
    },

    openEnvText() {
      const project = this.project;
      this.envText = dotenvFromVars(project?.env_vars, project?.env_comments);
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
      if (!confirm(t("Substituir todas as variáveis do projeto pelo texto do editor?"))) return;
      const saveProjectEnvResult = await this.store.saveProjectEnv(vars, comments);
      if (saveProjectEnvResult.ok) this.envTextOpen = false;
    },

    // ── Secrets do projeto ────────────────────────────────────────────
    newSecretName: "",
    newSecretValue: "",

    get secrets() {
      const project = this.project;
      return (project?.secrets || []).map((name) => ({ name, value: this.revealedSecrets[name] ?? null }));
    },

    /** 👁: pede o valor ao daemon (SecretReveal grava auditoria: quem, qual, quando; nunca o valor). */
    async revealSecret(name) {
      if (!confirm(t`Ver o valor do secret "${name}"? O valor vai aparecer na tela e o acesso fica registrado na auditoria do servidor (quem, qual secret e quando; nunca o valor).`)) return;
      const secretRevealResponse = await this.store.api.rpc({ SecretReveal: { project_id: this.store.selectedProjectId, name } });
      const value = secretRevealResponse.ok ? secretRevealResponse.value?.SecretValue : undefined;
      if (value === undefined) {
        this.store.toastError(secretRevealResponse.error || t("não foi possível ler o secret"));
        return;
      }
      this.revealedSecrets = { ...this.revealedSecrets, [name]: value };
    },
    hideSecret(name) {
      const { [name]: _hidden, ...rest } = this.revealedSecrets;
      this.revealedSecrets = rest;
    },
    copySecret(name) {
      return this.store.copyText(this.revealedSecrets[name] ?? "", t("valor"));
    },

    // ── Edição no lugar da chave/valor de uma variável ─────────────────
    // `envEdit` = { key, field: "key" | "value", draft } — a própria linha vira um input, sem levar
    // a variável para um formulário (numa lista grande o formulário ficava fora da tela).
    // Enter ou clicar fora grava (se mudou); Esc desiste. Chave: EnvKeyRename; valor: EnvValueSet.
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
    //   const projectId = this.store.selectedProjectId;
    //   if (edit.field === "key") {
    //     const to = edit.draft.trim();
    //     if (!to || to === row.key) return;
    //     const renameResponse = await this.store.api.rpcChecked({ EnvKeyRename: { project_id: projectId, from: row.key, to } });
    //     this.store.toastResult(renameResponse, t`renomeado: ${row.key} → ${to}`);
    //   } else {
    //     const current = row.isSecret ? row.secretName : row.value;
    //     if (edit.draft === current) return;
    //     const setResponse = await this.store.api.rpcChecked({
    //       EnvValueSet: { project_id: projectId, key: row.key, value: envValueFromDraft(edit.draft, row.isSecret) },
    //     });
    //     this.store.toastResult(setResponse, t`valor de ${row.key} salvo`);
    //   }
    //   await this.store.refreshNow();
    // },

    // ── Renomear (EnvKeyRename / SecretRename) ─────────────────────────
    // O valor nunca passa pela tela (nem pelo agente): só a chave da variável, ou o nome do secret
    // — e as variáveis que o referenciam são reapontadas pelo daemon.
    async projectRename(kind, from) {
      const answer = prompt(t`Renomear "${from}" para:`, from);
      const to = answer === null ? "" : answer.trim();
      if (!to || to === from) return;
      const body = { project_id: this.store.selectedProjectId, from, to };
      const renameResponse = await this.store.api.rpcChecked(
        kind === "secret" ? { SecretRename: body } : { EnvKeyRename: body },
      );
      this.store.toastResult(renameResponse, t`renomeado: ${from} → ${to}`);
      if (renameResponse.ok) await this.store.refreshNow();
    },

    // ── Movimentos entre escopos (SecretMove) ─────────────────────────
    // O destino dos "↓ para o serviço" é o serviço escolhido no seletor do topo da aba.
    moveTargetServiceId: "",
    get serviceOptions() {
      const projectId = this.store.selectedProjectId;
      return ((this.store.snap && this.store.snap.services) || [])
        .filter((entry) => entry.service.spec.project_id === projectId)
        .map((entry) => ({ id: entry.service.id, name: entry.service.spec.name }));
    },
    async projectMove(op, name, serviceId, doneMessage) {
      const secretMoveResponse = await this.store.api.rpcChecked({
        SecretMove: { project_id: this.store.selectedProjectId, service_id: serviceId || null, name, op },
      });
      this.store.toastResult(secretMoveResponse, doneMessage);
      if (secretMoveResponse.ok) await this.store.refreshNow();
    },
    targetService() {
      if (this.moveTargetServiceId) return this.moveTargetServiceId;
      this.store.toastError(t("Escolha antes o serviço de destino, no seletor do topo."));
      return null;
    },
    projectEnvToSecret(key) {
      if (!confirm(t`Mover a variável "${key}" para secret? O valor passa a ser guardado cifrado.`)) return;
      return this.projectMove("EnvToSecret", key, null, t`variável ${key} movida para secret`);
    },
    projectSecretToEnv(name) {
      if (!confirm(t`O valor de "${name}" deixa de ser cifrado e passa a aparecer em claro na variável (e no estado versionado). Continuar?`)) return;
      return this.projectMove("SecretToEnv", name, null, t`secret ${name} movido para variável`);
    },
    projectSecretToService(name) {
      const serviceId = this.targetService();
      if (serviceId && confirm(t`Mover o secret "${name}" para o serviço escolhido? Os outros serviços e jobs deixam de enxergá-lo.`)) return this.projectMove("ProjectSecretToService", name, serviceId, t`secret ${name} movido para o serviço`);
    },
    projectEnvToService(key) {
      const serviceId = this.targetService();
      if (serviceId && confirm(t`Mover a variável "${key}" para o serviço escolhido? Os outros serviços e jobs deixam de herdá-la.`)) return this.projectMove("EnvProjectToService", key, serviceId, t`variável ${key} movida para o serviço`);
    },

    async submitSecret() {
      const addSecretResult = await this.store.addSecret(this.newSecretName, this.newSecretValue);
      if (addSecretResult.ok) {
        this.newSecretName = "";
        this.newSecretValue = "";
      }
    },
  }));
});
