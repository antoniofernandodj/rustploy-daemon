// screens/network.js — a rede de servidores (docs/plano-rede-entre-servidores.md).
//
//   • `remoteServersSettings` — Settings → Servidores: colar o token de conexão de
//     outro rustploy, testar, renomear e remover. O token fica cifrado no daemon e
//     nunca volta para cá.
//   • `networkScreen` — a pasta "Rede": cada servidor cadastrado, os projetos e os
//     serviços dele, sob demanda, por `RemoteRpc` (a sessão continua sendo a deste
//     daemon). Abrir um serviço remoto é só leitura; "Deployar lá", "Exportar para
//     cá" e "Conectar a serviço local" são ações explícitas.
//   • `remoteLinkWindow` — a janela "Conectar serviço remoto": escolhe o serviço de
//     lá, o endereço e as variáveis, copia a chave entre os servidores
//     (`RemoteSecretCopy`, sem o valor passar por aqui) e grava o remote link.
import { t } from "../i18n.js";

/** `RemoteRpc` num servidor remoto; devolve o mesmo `{ ok, value, error }` do `rpcChecked`. */
export function remoteRpc(api, remoteServerId, command) {
  return api.rpcChecked({ RemoteRpc: { remote_server_id: remoteServerId, command } });
}

/** O status de um servidor como texto curto e uma classe de cor. */
export function remoteServerStatusLabel(server) {
  switch (server?.last_status) {
    case "Reachable":
      return { label: t("conectado"), kind: "ok" };
    case "Unreachable":
      return { label: t("sem resposta"), kind: "warn" };
    case "Unauthorized":
      return { label: t("token recusado"), kind: "warn" };
    case "Unsupported":
      return { label: t("versão sem rede de servidores"), kind: "warn" };
    default:
      return { label: t("não verificado"), kind: "muted" };
  }
}

/** O texto de um endereço de remote link (`https://host:porta`). */
export function remoteEndpointLabel(endpoint) {
  if (!endpoint) return "";
  const secure = endpoint.kind !== "PlainHostPort";
  const scheme = secure ? "https" : "http";
  const defaultPort = secure ? 443 : 80;
  const port = endpoint.port && endpoint.port !== defaultPort ? ":" + endpoint.port : "";
  const kind = {
    HttpsDomain: t("domínio HTTPS"),
    HttpsHostPort: t("porta com TLS"),
    PlainHostPort: t("em claro (rede privada)"),
  }[endpoint.kind] || "";
  return scheme + "://" + endpoint.host + port + "  ·  " + kind;
}

document.addEventListener("alpine:init", () => {
  // ── Settings → Servidores ─────────────────────────────────────────────
  Alpine.data("remoteServersSettings", () => ({
    get store() {
      return Alpine.store("app");
    },
    remoteServerName: "",
    remoteServerAccessKey: "",
    remoteServerStatus: "",
    remoteServerTestError: "",
    remoteServerDeletePendingId: "",
    remoteServerRenameId: "",
    remoteServerRenameName: "",

    init() {
      this.$watch(() => this.store.settingsTab, (tab) => {
        if (tab === "servers") this.store.remoteServerRefresh();
      });
    },

    get rows() {
      return (this.store.remoteServers || []).map((server) => {
        const status = remoteServerStatusLabel(server);
        return {
          id: server.id,
          name: server.name,
          address: server.scheme + "://" + server.address,
          version: server.daemon_version || "—",
          status: status.label,
          kind: status.kind,
          error: server.last_error || "",
          checked: server.last_checked_at ? new Date(server.last_checked_at).toLocaleString() : t("nunca"),
        };
      });
    },

    async save() {
      const accessKey = this.remoteServerAccessKey.trim();
      if (!accessKey) {
        this.remoteServerTestError = t("cole o token de conexão do outro servidor");
        return;
      }
      this.remoteServerStatus = t("testando a conexão…");
      this.remoteServerTestError = "";
      const saveResponse = await this.store.api.rpcChecked({
        RemoteServerSave: { name: this.remoteServerName.trim() || null, access_key: accessKey },
      });
      if (saveResponse.ok && saveResponse.value?.RemoteServer) {
        this.remoteServerName = "";
        this.remoteServerAccessKey = "";
        this.remoteServerStatus = t("servidor cadastrado");
        this.store.toastOk(t`Servidor ${saveResponse.value.RemoteServer.name} cadastrado`);
        await this.store.remoteServerRefresh();
      } else {
        this.remoteServerStatus = "";
        this.remoteServerTestError = saveResponse.error || t("resposta inesperada do daemon");
        this.store.toastError(this.remoteServerTestError);
      }
    },

    async test(remoteServerId) {
      const testResponse = await this.store.api.rpcChecked({ RemoteServerTest: { id: remoteServerId } });
      const server = testResponse.value?.RemoteServer;
      if (testResponse.ok && server) {
        const status = remoteServerStatusLabel(server);
        if (server.last_status === "Reachable") this.store.toastOk(server.name + ": " + status.label);
        else this.store.toastError(server.name + ": " + status.label);
      } else {
        this.store.toastError("erro: " + testResponse.error);
      }
      await this.store.remoteServerRefresh();
    },

    startRename(row) {
      this.remoteServerRenameId = row.id;
      this.remoteServerRenameName = row.name;
    },

    async rename() {
      const renameResponse = await this.store.api.rpcChecked({
        RemoteServerSave: { id: this.remoteServerRenameId, name: this.remoteServerRenameName.trim() },
      });
      this.store.toastResult(renameResponse, t("servidor renomeado"));
      if (renameResponse.ok) this.remoteServerRenameId = "";
      await this.store.remoteServerRefresh();
    },

    async remove(row) {
      if (!confirm(t`Remover o cadastro de ${row.name}? Nada muda no servidor remoto; os remote links que apontam para ele continuam entregando o que gravaram.`)) return;
      this.remoteServerDeletePendingId = row.id;
      const deleteResponse = await this.store.api.rpcChecked({ RemoteServerDelete: { id: row.id } });
      this.remoteServerDeletePendingId = "";
      this.store.toastResult(deleteResponse, t("servidor removido"));
      await this.store.remoteServerRefresh();
    },
  }));

  // ── Rede ──────────────────────────────────────────────────────────────
  Alpine.data("networkScreen", () => ({
    get store() {
      return Alpine.store("app");
    },
    networkServerId: "",
    networkProjectId: "",
    networkProjects: [],
    // A Infra do servidor aberto (InfraList), como a pasta Infra da GUI; null se o servidor não respondeu.
    networkInfra: null,
    networkInfraOpen: false,
    networkServices: [],
    networkService: null,
    networkLoading: false,
    networkError: "",
    networkImportProjectId: "",
    // As variáveis e os nomes dos secrets do projeto/serviço remoto aberto, com caixa de marcar (só leitura).
    networkEnvRows: [],
    networkSecretRows: [],

    init() {
      this.$watch(() => this.store.view, (view) => {
        if (view === "network") this.store.remoteServerRefresh();
      });
      if (this.store.view === "network") this.store.remoteServerRefresh();
    },

    get server() {
      return (this.store.remoteServers || []).find((server) => server.id === this.networkServerId) || null;
    },
    get serverRows() {
      return (this.store.remoteServers || []).map((server) => ({
        id: server.id,
        name: server.name,
        address: server.address,
        ...remoteServerStatusLabel(server),
      }));
    },
    get project() {
      return this.networkProjects.find((project) => project.id === this.networkProjectId) || null;
    },
    get offline() {
      return this.server && this.server.last_status !== "Reachable";
    },
    get localProjects() {
      return ((this.store.snap && this.store.snap.projects) || []).filter((project) => !project.infra_host);
    },
    get breadcrumb() {
      const parts = [t("Rede")];
      if (this.server) parts.push(this.server.name);
      if (this.networkInfraOpen) parts.push("Infra");
      if (this.project) parts.push(this.project.name);
      if (this.networkService) parts.push(this.networkService.spec.name);
      return parts.join("  ›  ");
    },
    get serviceRows() {
      return this.networkServices.map((service) => ({
        id: service.id,
        name: service.spec.name,
        status: typeof service.status === "string" ? service.status : Object.keys(service.status || {})[0] || "",
        domains: (service.spec.domains || []).map((route) => route.domain).join(", "),
      }));
    },
    get serviceDetailRows() {
      const spec = this.networkService?.spec;
      if (!spec) return [];
      const source = Object.keys(spec.source || {})[0] || "";
      return [
        { key: t("Fonte"), value: source },
        { key: t("Porta"), value: String(spec.port || "") },
        { key: t("Domínios"), value: (spec.domains || []).map((route) => (route.tls ? "https://" : "http://") + route.domain).join(", ") || "—" },
        { key: t("Portas do host"), value: (spec.tcp_ports || []).map((route) => route.host_port).join(", ") || "—" },
        { key: t("Variáveis"), value: (spec.env_vars || []).map((envVar) => envVar.key).join(", ") || "—" },
      ];
    },

    async load(step, run) {
      this.networkLoading = true;
      this.networkError = "";
      const loadResponse = await run();
      this.networkLoading = false;
      if (!loadResponse.ok) this.networkError = loadResponse.error || t("resposta inesperada do daemon");
      return loadResponse;
    },

    async openServer(remoteServerId) {
      this.networkServerId = remoteServerId;
      this.networkProjectId = "";
      this.networkService = null;
      this.networkServices = [];
      this.networkInfra = null;
      this.networkInfraOpen = false;
      const projectsResponse = await this.load("projects", () => remoteRpc(this.store.api, remoteServerId, "ProjectList"));
      const projects = (projectsResponse.ok && projectsResponse.value?.Projects) || [];
      // O hospedeiro da Infra de lá não é projeto de ninguém: vira a pasta Infra, como na GUI. Em servidor
      // antigo (sem a marca) é o projeto que só tem itens da Infra; com outro serviço dentro, continua à vista.
      const visible = [];
      for (const project of projects) {
        if (project.infra_host) continue;
        const servicesResponse = await remoteRpc(this.store.api, remoteServerId, { ServiceList: { project_id: project.id } });
        const services = (servicesResponse.ok && servicesResponse.value?.Services) || [];
        const onlyInfra = services.length > 0 && services.every((record) => record.spec?.shared?.infra === true);
        if (!onlyInfra) visible.push(project);
      }
      this.networkProjects = visible;
      const infraResponse = await remoteRpc(this.store.api, remoteServerId, "InfraList");
      this.networkInfra = infraResponse.ok ? infraResponse.value?.Infra || [] : null;
    },

    get infraRows() {
      return (this.networkInfra || []).map((item) => ({
        id: item.service_id,
        name: item.name,
        product: item.product,
        category: item.category,
        status: item.status,
      }));
    },

    async openProject(projectId) {
      this.networkProjectId = projectId;
      this.networkService = null;
      const servicesResponse = await this.load("services", () =>
        remoteRpc(this.store.api, this.networkServerId, { ServiceList: { project_id: projectId } }));
      this.networkServices = (servicesResponse.ok && servicesResponse.value?.Services) || [];
      await this.loadRemoteEnv();
    },

    async openService(serviceId) {
      const serviceResponse = await this.load("service", () =>
        remoteRpc(this.store.api, this.networkServerId, { ServiceGet: { id: serviceId } }));
      this.networkService = (serviceResponse.ok && serviceResponse.value?.Service) || null;
      this.networkImportProjectId = this.store.selectedProjectId || this.localProjects[0]?.id || "";
      await this.loadRemoteEnv();
    },

    /** As variáveis e os nomes dos secrets do que está aberto (o valor de um secret nunca vem). */
    async loadRemoteEnv() {
      const service = this.networkService;
      const envVars = service ? service.spec.env_vars || [] : this.project?.env_vars || [];
      this.networkEnvRows = envVars.map((envVar) => ({
        key: envVar.key,
        valueLabel: envVar.value?.Secret ? "secret: " + envVar.value.Secret : envVar.value?.Plain ?? "",
        chosen: false,
      }));
      this.networkSecretRows = [];
      if (!this.networkProjectId) return;
      const secretsResponse = await remoteRpc(this.store.api, this.networkServerId, {
        SecretList: { project_id: this.networkProjectId, ...(service ? { service_id: service.id } : {}) },
      });
      const names = (secretsResponse.ok && secretsResponse.value?.SecretNames) || [];
      this.networkSecretRows = [...names].sort().map((name) => ({ name, chosen: false }));
    },
    chooseAllRemoteEnv(chosen) {
      for (const row of this.networkEnvRows) row.chosen = chosen;
      for (const row of this.networkSecretRows) row.chosen = chosen;
    },
    /** "Importar…": abre o assistente com este item como origem e o que foi marcado. */
    importSelected() {
      this.store.openImportWin({
        serverId: this.networkServerId,
        projectId: this.networkProjectId,
        serviceId: this.networkService ? this.networkService.id : "",
        label: this.breadcrumb.split("  ›  ").slice(1).join("  ›  "),
        variables: this.networkEnvRows.filter((row) => row.chosen).map((row) => row.key),
        secrets: this.networkSecretRows.filter((row) => row.chosen).map((row) => row.name),
      });
    },

    up() {
      if (this.networkInfraOpen) this.networkInfraOpen = false;
      else if (this.networkService) this.networkService = null;
      else if (this.networkProjectId) this.networkProjectId = "";
      else this.networkServerId = "";
    },

    async deployThere() {
      const service = this.networkService;
      if (!service || this.offline) return;
      if (!confirm(t`Deployar ${service.spec.name} em ${this.server.name}?`)) return;
      const deployResponse = await remoteRpc(this.store.api, this.networkServerId, { DeployStart: { service_id: service.id } });
      this.store.toastResult(deployResponse, t`Deploy de ${service.spec.name} enfileirado em ${this.server.name}`);
    },

    /**
     * Busca o pacote (sem valores) no remoto, copia os secrets que ele usa e
     * abre o "Importar" do Novo serviço já com o pacote.
     */
    async exportHere() {
      const service = this.networkService;
      if (!service || this.offline || !this.networkImportProjectId) return;
      const exportResponse = await remoteRpc(this.store.api, this.networkServerId, {
        ServiceExport: { service_id: service.id, include_values: false, project_env_keys: [] },
      });
      const bundle = exportResponse.value?.ServiceBundleYaml;
      if (!exportResponse.ok || !bundle) {
        this.store.toastError("erro: " + (exportResponse.error || t("resposta inesperada do daemon")));
        return;
      }
      await this.copySecretsHere(service);
      this.store.pendingImportYaml = bundle.yaml;
      this.store.openProject(this.networkImportProjectId);
      this.store.openNewService("import");
    },

    /**
     * Os secrets que o serviço remoto usa vão selados para o projeto daqui
     * (`RemoteServiceSecretsCopy`, sem o valor passar por aqui). Um que já
     * exista aqui com outro valor fica como está e vira aviso; falhar não
     * impede o import.
     */
    async copySecretsHere(service) {
      const copyResponse = await this.store.api.rpcChecked({
        RemoteServiceSecretsCopy: {
          remote_server_id: this.networkServerId,
          remote_service_id: service.id,
          project_id: this.networkImportProjectId,
        },
      });
      const items = copyResponse.value?.RemoteServiceSecretsCopied;
      if (!copyResponse.ok || !items) {
        this.store.toastWarn(t`Secrets não copiados: ${copyResponse.error || t("resposta inesperada do daemon")}`);
        return;
      }
      const copied = items.filter((item) => !item.error).map((item) => item.name);
      const failed = items.filter((item) => item.error).map((item) => `${item.name} (${item.error})`);
      if (copied.length) this.store.toastOk(t`Secrets copiados para o projeto: ${copied.join(", ")}`);
      if (failed.length) this.store.toastWarn(t`Secrets não copiados: ${failed.join("; ")}`);
    },

    connectToLocal() {
      const service = this.networkService;
      if (!service) return;
      this.store.openRemoteLinkWin({
        remoteServerId: this.networkServerId,
        remoteProjectId: this.networkProjectId,
        remoteServiceId: service.id,
      });
    },
  }));

  // ── Importar de outro servidor (modal) ────────────────────────────────
  // O assistente da GUI (components/remote_env_import), em quatro passos: De onde → Para onde → O quê →
  // Resumo. Abre pelo botão "Importar de outro servidor…" da tela Rede (começa em "De onde") e pelas
  // listas de variáveis/secrets de um projeto ou serviço de outro servidor (a origem vem dada e começa em
  // "Para onde", com o que foi marcado). Prévia por `RemoteEnvImportPlan`, gravação por `RemoteEnvImport`;
  // o valor dos secrets vai selado de servidor para servidor.
  // docs/plano-importar-env-e-secrets-entre-servidores.md.
  Alpine.data("remoteEnvImport", () => ({
    get store() {
      return Alpine.store("app");
    },
    importStep: "source",
    importFixed: false,
    importLabel: "",
    importProblem: "",
    importServers: [],
    importServerId: "",
    importProjects: [],
    importSourceProjectId: "",
    importServices: [],
    importSourceServiceId: "",
    importDestProjectId: "",
    importDestServiceId: "",
    importPreVariables: [],
    importPreSecrets: [],
    importVariables: [],
    importSecrets: [],
    importReplace: false,
    importResult: [],

    init() {
      this.$watch("$store.app.importWin", (win) => (win ? this.start(win) : null));
    },

    get importStepNumber() {
      return { source: 1, destination: 2, choose: 3, done: 4 }[this.importStep];
    },
    get importLocalProjects() {
      return (this.store.snap?.projects || []).filter((project) => !project.infra_host).map((project) => ({ id: project.id, name: project.name }));
    },
    get importLocalServices() {
      return (this.store.snap?.services || [])
        .filter((entry) => entry.service.spec.project_id === this.importDestProjectId)
        .map((entry) => ({ id: entry.service.id, name: entry.service.spec.name }));
    },
    importHereLabel(here) {
      if (here === "same") return t("já existe aqui, igual");
      if (here === "different") return t("já existe aqui, com outro valor");
      return "";
    },
    importLocation(serverId, projectId, serviceId) {
      const location = { project_id: projectId };
      if (serverId) location.remote_server_id = serverId;
      if (serviceId) location.service_id = serviceId;
      return location;
    },

    async start(win) {
      this.importProblem = "";
      this.importVariables = [];
      this.importSecrets = [];
      this.importResult = [];
      this.importReplace = false;
      this.importDestProjectId = "";
      this.importDestServiceId = "";
      this.importPreVariables = win.variables || [];
      this.importPreSecrets = win.secrets || [];
      if (win.serverId) {
        // Aberto numa lista de outro servidor: a origem é dele, falta dizer para onde.
        this.importFixed = true;
        this.importServerId = win.serverId;
        this.importSourceProjectId = win.projectId || "";
        this.importSourceServiceId = win.serviceId || "";
        this.importLabel = win.label || "";
        this.importStep = "destination";
        return;
      }
      this.importFixed = false;
      this.importStep = "source";
      this.importServerId = "";
      this.importSourceProjectId = "";
      this.importSourceServiceId = "";
      this.importProjects = [];
      this.importServices = [];
      const listResponse = await this.store.api.rpcChecked("RemoteServerList");
      this.importServers = listResponse.ok ? listResponse.value?.RemoteServers || [] : [];
      if (!listResponse.ok) this.importProblem = listResponse.error || "";
    },
    closeImport() {
      this.store.importWin = null;
    },
    async pickImportServer() {
      this.importProjects = [];
      this.importServices = [];
      this.importSourceProjectId = "";
      this.importSourceServiceId = "";
      if (!this.importServerId) return;
      const projectsResponse = await remoteRpc(this.store.api, this.importServerId, "ProjectList");
      if (!projectsResponse.ok) {
        this.importProblem = projectsResponse.error || "";
        return;
      }
      this.importProblem = "";
      // O hospedeiro da Infra de lá não é projeto de ninguém (a árvore também o esconde).
      this.importProjects = (projectsResponse.value?.Projects || []).filter((project) => !project.infra_host);
    },
    async pickImportSourceProject() {
      this.importServices = [];
      this.importSourceServiceId = "";
      if (!this.importServerId || !this.importSourceProjectId) return;
      const servicesResponse = await remoteRpc(this.store.api, this.importServerId, {
        ServiceList: { project_id: this.importSourceProjectId },
      });
      if (!servicesResponse.ok) {
        this.importProblem = servicesResponse.error || "";
        return;
      }
      this.importServices = (servicesResponse.value?.Services || []).map((record) => ({ id: record.id, name: record.spec.name }));
    },
    pickImportDestProject() {
      this.importDestServiceId = "";
    },
    toImportDestination() {
      if (!this.importServerId || !this.importSourceProjectId) {
        this.importProblem = t("escolha o servidor e o projeto de origem");
        return;
      }
      const server = this.importServers.find((item) => item.id === this.importServerId);
      const project = this.importProjects.find((item) => item.id === this.importSourceProjectId);
      const service = this.importServices.find((item) => item.id === this.importSourceServiceId);
      this.importLabel = [server?.name, project?.name, service?.name].filter(Boolean).join("  ›  ");
      this.importProblem = "";
      this.importStep = "destination";
    },
    importBack() {
      this.importProblem = "";
      this.importStep = this.importStep === "destination" && !this.importFixed ? "source" : "destination";
    },
    importSource() {
      return this.importLocation(this.importServerId, this.importSourceProjectId, this.importSourceServiceId);
    },
    importDestination() {
      return this.importLocation(null, this.importDestProjectId, this.importDestServiceId);
    },
    async loadImportPlan() {
      if (!this.importDestProjectId) {
        this.importProblem = t("escolha o projeto daqui");
        return;
      }
      const planResponse = await this.store.api.rpcChecked({
        RemoteEnvImportPlan: { source: this.importSource(), destination: this.importDestination() },
      });
      const plan = planResponse.value?.RemoteEnvImportPlan;
      if (!planResponse.ok || !plan) {
        this.importProblem = planResponse.error || t("resposta inválida do daemon");
        return;
      }
      this.importVariables = (plan.variables || []).map((variable) => {
        const secret = variable.value?.Secret ?? "";
        return {
          key: variable.key,
          secret,
          valueLabel: secret ? "secret: " + secret : variable.value?.Plain ?? "",
          here: variable.here,
          hereLabel: this.importHereLabel(variable.here),
          chosen: false,
        };
      });
      this.importSecrets = (plan.secrets || []).map((secret) => ({
        name: secret.name,
        scopeLabel: secret.source_scope === "service" ? t("do serviço") : t("do projeto"),
        existsHere: secret.exists_here,
        chosen: false,
      }));
      // O que já estava marcado na lista de onde se veio (uma variável com secret marca o secret junto).
      for (const row of this.importVariables) {
        if (this.importPreVariables.includes(row.key)) this.toggleImportVariable(row, true);
      }
      for (const row of this.importSecrets) {
        if (this.importPreSecrets.includes(row.name)) row.chosen = true;
      }
      this.importProblem = "";
      this.importStep = "choose";
    },
    /** Marcar uma variável que aponta para um secret marca o secret junto. */
    toggleImportVariable(row, chosen) {
      row.chosen = chosen;
      if (chosen && row.secret) {
        for (const secret of this.importSecrets) if (secret.name === row.secret) secret.chosen = true;
      }
    },
    chooseAllImport(chosen) {
      for (const row of this.importVariables) row.chosen = chosen;
      for (const row of this.importSecrets) row.chosen = chosen;
    },
    async runImport() {
      const variables = this.importVariables.filter((row) => row.chosen);
      const secrets = this.importSecrets.filter((row) => row.chosen);
      if (!variables.length && !secrets.length) {
        this.importProblem = t("marque pelo menos uma variável ou secret");
        return;
      }
      const conflict = variables.some((row) => row.here === "different") || secrets.some((row) => row.existsHere);
      if (
        this.importReplace &&
        conflict &&
        !confirm(
          t("Substituir o que já existe aqui?") +
            "\n\n" +
            t("As variáveis e os secrets marcados que já existem aqui ficam com o valor da origem. Quem os usa só recebe o novo no próximo deploy."),
        )
      ) {
        return;
      }
      const importResponse = await this.store.api.rpcChecked({
        RemoteEnvImport: {
          source: this.importSource(),
          destination: this.importDestination(),
          variables: variables.map((row) => row.key),
          secrets: secrets.map((row) => row.name),
          on_exists: this.importReplace ? "Replace" : "Keep",
        },
      });
      const items = importResponse.value?.RemoteEnvImported;
      if (!importResponse.ok || !items) {
        this.importProblem = importResponse.error || t("resposta inválida do daemon");
        return;
      }
      const outcome = {
        imported: t("importado"),
        replaced: t("substituído"),
        kept: t("mantido como estava"),
        failed: t("falhou"),
      };
      this.importResult = items.map(
        (item) =>
          (item.kind === "secret" ? t("secret") : t("variável")) +
          " " +
          item.name +
          ": " +
          (outcome[item.outcome] || item.outcome) +
          (item.error ? " (" + item.error + ")" : ""),
      );
      const failed = items.filter((item) => item.outcome === "failed").length;
      if (failed) this.store.toastWarn(t`Importação concluída, ${failed} com falha`);
      else this.store.toastOk(t("Importação concluída"));
      this.importProblem = "";
      this.importStep = "done";
      await this.store.refreshNow();
      window.dispatchEvent(new CustomEvent("rustploy-env-imported"));
    },
  }));

  // ── Janela: Conectar serviço remoto ───────────────────────────────────
  Alpine.data("remoteLinkWindow", () => ({
    get store() {
      return Alpine.store("app");
    },
    remoteLinkServiceId: "",
    remoteLinkServerId: "",
    remoteLinkProjectId: "",
    remoteLinkRemoteServiceId: "",
    remoteLinkProjects: [],
    remoteLinkServices: [],
    remoteLinkEndpointIndex: 0,
    remoteLinkPrefix: "",
    remoteLinkSecretName: "",
    remoteLinkGenerate: true,
    remoteLinkReplace: false,
    remoteLinkAllowPlain: false,
    remoteLinkNames: {},
    remoteLinkPlan: null,
    remoteLinkError: "",
    remoteLinkSteps: [],
    remoteLinkDone: false,

    init() {
      this.$watch("$store.app.remoteLinkWin", (remoteLinkWindow) => (remoteLinkWindow ? this.open(remoteLinkWindow) : null));
    },

    get localServices() {
      const projects = this.store.snap?.projects || [];
      return (this.store.snap?.services || []).map((entry) => {
        const project = projects.find((candidate) => candidate.id === entry.service.spec.project_id);
        return {
          id: entry.service.id,
          projectId: entry.service.spec.project_id,
          label: entry.service.spec.name + "  ·  " + (project ? project.name : ""),
        };
      });
    },
    get endpointOptions() {
      return (this.remoteLinkPlan?.endpoint_options || []).map((endpoint, index) => ({ index, label: remoteEndpointLabel(endpoint) }));
    },
    get chosenEndpoint() {
      return this.remoteLinkPlan?.endpoint_options?.[this.remoteLinkEndpointIndex] || null;
    },
    get plainChosen() {
      return this.chosenEndpoint?.kind === "PlainHostPort";
    },
    get envRows() {
      return (this.remoteLinkPlan?.env || []).map((envVar) => ({
        name: envVar.name,
        value: envVar.value != null ? envVar.value : "secret:" + envVar.secret_name,
      }));
    },
    get canSave() {
      return this.remoteLinkPlan && !this.remoteLinkDone && (!this.plainChosen || this.remoteLinkAllowPlain);
    },

    async open(options) {
      this.remoteLinkServiceId = options.serviceId || "";
      this.remoteLinkServerId = options.remoteServerId || (this.store.remoteServers[0]?.id || "");
      this.remoteLinkProjectId = options.remoteProjectId || "";
      this.remoteLinkRemoteServiceId = options.remoteServiceId || "";
      this.remoteLinkPlan = null;
      this.remoteLinkError = "";
      this.remoteLinkSteps = [];
      this.remoteLinkDone = false;
      this.remoteLinkPrefix = "";
      this.remoteLinkSecretName = "";
      this.remoteLinkNames = {};
      this.remoteLinkAllowPlain = false;
      this.remoteLinkReplace = false;
      this.remoteLinkGenerate = true;
      await this.store.remoteServerRefresh();
      if (this.remoteLinkServerId) await this.serverChanged(true);
    },

    close() {
      this.store.remoteLinkWin = null;
    },

    async serverChanged(keepSelection = false) {
      if (!keepSelection) {
        this.remoteLinkProjectId = "";
        this.remoteLinkRemoteServiceId = "";
      }
      this.remoteLinkPlan = null;
      const projectsResponse = await remoteRpc(this.store.api, this.remoteLinkServerId, "ProjectList");
      this.remoteLinkProjects = ((projectsResponse.ok && projectsResponse.value?.Projects) || []).filter((project) => !project.infra_host);
      if (!projectsResponse.ok) this.remoteLinkError = projectsResponse.error;
      if (this.remoteLinkProjectId) await this.projectChanged(true);
    },

    async projectChanged(keepSelection = false) {
      if (!keepSelection) this.remoteLinkRemoteServiceId = "";
      this.remoteLinkPlan = null;
      if (!this.remoteLinkProjectId) return;
      const servicesResponse = await remoteRpc(this.store.api, this.remoteLinkServerId, { ServiceList: { project_id: this.remoteLinkProjectId } });
      this.remoteLinkServices = (servicesResponse.ok && servicesResponse.value?.Services) || [];
      if (this.remoteLinkRemoteServiceId) await this.preview();
    },

    /** `RemoteLinkPlan`: nada é gravado. */
    async preview() {
      this.remoteLinkError = "";
      if (!this.remoteLinkServiceId || !this.remoteLinkRemoteServiceId) return;
      const names = {};
      for (const [suffix, name] of Object.entries(this.remoteLinkNames)) if (name !== "") names[suffix] = name;
      const planResponse = await this.store.api.rpcChecked({
        RemoteLinkPlan: {
          service_id: this.remoteLinkServiceId,
          remote_server_id: this.remoteLinkServerId,
          remote_project_id: this.remoteLinkProjectId,
          remote_service_id: this.remoteLinkRemoteServiceId,
          endpoint: this.remoteLinkPlan ? this.chosenEndpoint : null,
          env_prefix: this.remoteLinkPrefix.trim() || null,
          env_names: names,
          secret_name: this.remoteLinkSecretName.trim() || null,
        },
      });
      if (!planResponse.ok || !planResponse.value?.RemoteLinkPlan) {
        this.remoteLinkError = planResponse.error || t("resposta inesperada do daemon");
        return;
      }
      this.remoteLinkPlan = planResponse.value.RemoteLinkPlan;
      this.remoteLinkEndpointIndex = 0;
      this.remoteLinkPrefix = this.remoteLinkPlan.link.env_prefix;
      this.remoteLinkSecretName = this.remoteLinkPlan.link.secret_name;
    },

    /** Copia a chave (gera lá se faltar), grava o link e oferece os deploys. Qualquer falha para tudo. */
    async save() {
      if (!this.canSave) return;
      this.remoteLinkError = "";
      this.remoteLinkSteps = [];
      const local = this.localServices.find((service) => service.id === this.remoteLinkServiceId);
      const link = { ...this.remoteLinkPlan.link, endpoint: this.chosenEndpoint };
      if (link.secret_name) {
        const copyResponse = await this.store.api.rpcChecked({
          RemoteSecretCopy: {
            source: { remote_server_id: this.remoteLinkServerId, project_id: this.remoteLinkProjectId, service_id: this.remoteLinkRemoteServiceId },
            destination: { project_id: local?.projectId, service_id: this.remoteLinkServiceId },
            name: link.secret_name,
            generate_if_missing: this.remoteLinkGenerate,
            kind: "Hex",
            on_exists: this.remoteLinkReplace ? "Replace" : "Keep",
          },
        });
        const copied = copyResponse.value?.RemoteSecretCopied;
        if (!copyResponse.ok || !copied) {
          this.remoteLinkError = copyResponse.error || t("resposta inesperada do daemon");
          this.store.toastError(this.remoteLinkError);
          return;
        }
        this.remoteLinkSteps = copied.steps;
        link.last_fingerprint = copied.fingerprint;
      }
      const setResponse = await this.store.api.rpcChecked({
        RemoteLinkSet: { service_id: this.remoteLinkServiceId, link, allow_plain: this.remoteLinkAllowPlain },
      });
      if (!setResponse.ok) {
        this.remoteLinkError = setResponse.error;
        this.store.toastError(setResponse.error);
        return;
      }
      this.remoteLinkDone = true;
      this.store.toastOk(t`Remote link gravado em ${local ? local.label : this.remoteLinkServiceId}`);
      await this.store.refreshNow();
    },

    async deployRemote() {
      const deployResponse = await remoteRpc(this.store.api, this.remoteLinkServerId, { DeployStart: { service_id: this.remoteLinkRemoteServiceId } });
      this.store.toastResult(deployResponse, t("deploy remoto enfileirado"));
    },

    async deployLocal() {
      const deployResponse = await this.store.api.rpcChecked({ DeployStart: { service_id: this.remoteLinkServiceId } });
      this.store.toastResult(deployResponse, t("deploy enfileirado"));
    },
  }));
});
