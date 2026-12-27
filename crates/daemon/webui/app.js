// app.js — único <script type="module"> carregado por index.html. Orquestra
// a ordem de boot do Alpine "na mão" (em vez do CDN clássico com `defer`):
// um `<script defer>` do Alpine e módulos ES separados entram na mesma fila
// de execução em ordem, mas plugins/CDNs alternativos podem correr fora de
// ordem — e um `Alpine.store`/`Alpine.data` registrado DEPOIS que o Alpine já
// disparou `alpine:init` nunca é visto (x-show/x-data leem `undefined` e a
// tela fica em branco). Aqui a ordem é garantida pelos próprios `import`
// (sempre resolvidos antes do corpo do módulo que os declara):
//   1. screens/*.js rodam primeiro — só REGISTRAM listeners de `alpine:init`.
//   2. Alpine é importado como módulo (não via `<script>` solto).
//   3. este módulo registra o `Alpine.store('app', …)` (a "ctx" global).
//   4. só então `Alpine.start()` — dispara `alpine:init`, todos os
//      listeners acima já registrados.
import "./screens/login.js";
import "./screens/dashboard.js";
import "./screens/running.js";
import "./screens/deploy_engine.js";
import "./screens/monitoring.js";
import "./screens/ingress.js";
import "./screens/runtime.js";
import "./screens/volumes.js";
import "./screens/infra.js";
import "./screens/notifications.js";
import "./screens/reminder_form.js";
import "./screens/email_settings.js";
import "./screens/schedules.js";
import "./screens/settings.js";
import "./screens/projects.js";
import "./screens/project_detail.js";
import "./screens/new_service.js";
import "./screens/service_detail.js";
import "./screens/service_bundle.js";
import "./screens/job_env.js";
import "./screens/network.js";
import "./screens/dependencies.js";
import Alpine from "https://cdn.jsdelivr.net/npm/alpinejs@3.x.x/dist/module.esm.js";
import { Api, decodeAccessKey, encodeAccessKey } from "./net/api.js";
import { openStream } from "./net/sse.js";
import { registerDirectives } from "./directives.js";
import { registerWindows } from "./wm.js";
import { registerIcons } from "./icons.js";
import { registerBusy } from "./busy.js";
import { registerNotifications } from "./notifications.js";
import { registerRepoPicker } from "./repo_picker.js";
import { buildZip } from "./zip.js";
import { base64ToBytes, decodeRecoveryKit } from "./recovery_kit.js";
import {
  withBranch,
  formatUptime,
  formatBytes,
  stripAnsi,
  oauthRedirectUri,
  timeHms,
  dateDayMonthHourMinuteSecond,
  dateDayMonthHourMinute,
  dateTimeFull,
  logExecutionRows,
  runtimeCleanupLastRunSummary,
  shortReason,
  deployStateTerminal,
  hourMinuteJoin,
  hourMinuteSplit,
  repoRefView,
  jobSummaryRows,
  retentionHours,
  isReservedProjectName,
  reservedProjectNameError,
} from "./format.js";
import { registerI18n, t } from "./i18n.js";

window.Alpine = Alpine;
registerI18n(Alpine);
registerDirectives(Alpine);
registerWindows(Alpine);
registerIcons(Alpine);
registerBusy(Alpine);
registerNotifications(Alpine);
registerRepoPicker(Alpine);

const PREFS_KEY = "rustploy.prefs";

// Mesma largura do bloco "Celular" no fim do app.css: até ela o menu é uma gaveta.
const phoneQuery = window.matchMedia("(max-width: 760px)");

function loadPrefs() {
  try {
    return JSON.parse(localStorage.getItem(PREFS_KEY) || "{}");
  } catch {
    return {};
  }
}

function savePrefs(preferences) {
  localStorage.setItem(PREFS_KEY, JSON.stringify(preferences));
}

document.addEventListener("alpine:init", () => {
  const prefs = loadPrefs();

  // Girar o aparelho ou redimensionar a janela troca gaveta e barra lateral.
  phoneQuery.addEventListener("change", (event) => {
    Alpine.store("app").menuOpen = !event.matches;
  });

  Alpine.store("app", {
    // ── Sessão / navegação (≈ ctx.screen/ctx.view do glacier) ────────────
    screen: "login",
    view: "deployments",
    // No celular começa fechado: a gaveta cobriria a tela.
    menuOpen: !phoneQuery.matches,
    closeMenuOnPhone() {
      if (phoneQuery.matches) this.menuOpen = false;
    },
    connected: false,
    statusLine: t("pronto para conectar"),
    error: "",

    // ── Formulário de login ───────────────────────────────────────────
    // Um campo só: o token de conexão (endereço + token). O endereço dentro
    // dela não é usado para conectar — a webui é sempre servida pelo próprio
    // daemon, então o servidor é a própria origem da página.
    accessKey: prefs.rememberAccessKey && prefs.accessKey ? prefs.accessKey : "",
    rememberAccessKey: !!prefs.rememberAccessKey,
    // A chave deste servidor, para Settings → copiar (GET /api/access-key).
    serverAccessKey: "",
    // O `claude mcp add …` deste servidor, com o token, para Settings → copiar.
    serverMcpCommand: "",
    serverMcpCommandCodex: "",
    serverMcpCommandGemini: "",
    // `https://<domínio>/mcp`, para o conector do claude.ai (só aceita a 443). Vazio = não publicado.
    serverMcpHttpsUrl: "",

    // ── Sessão ativa ─────────────────────────────────────────────────
    api: null,
    stream: null,
    search: "",

    // ── Dados do snapshot (≈ State.snap) ────────────────────────────
    snap: null,
    dataLoading: true,
    daemonVersion: "",
    daemonUptime: "…",
    servicesLabel: "…",
    deploymentsMessage: "",

    // ── Eventos ao vivo do bus (≈ State.metrics_by_id / ctx.sys_*) ─────
    // Só chegam por /api/events kind="bus" — o snapshot periódico (2s) não
    // carrega métricas por container nem do host (ver onStreamEvent).
    metricsById: {}, // service_id -> ContainerMetricsPoint
    hostCpu: "—",
    // Relógio do servidor, no fuso dele (vazio até a primeira amostra, ou num daemon antigo).
    serverClock: "",
    hostMemory: "—",
    hostDisk: "—",
    hostLoad: "—",

    // ── Runtime / Registry (aba Runtime) ──────────────────────────────────
    runtimeTab: "containers",
    onlyUsedImages: false,
    onlyUsedVolumes: false,
    onlyOrphanVolumes: false,
    onlyUsedNetworks: false,
    pruneAllImages: false,
    pruneAllVolumes: false,
    registrySelectedRepo: "",
    registryTags: [],
    registryTagsLoading: false,
    registryTokens: [],

    // ── Jobs (one-shot) ──────────────────────────────────────────────────
    repoRefsById: {}, // service_id ou job_id -> GitRepoRef (situação do repositório)
    serviceWarmById: {}, // service_id -> ServiceWarmStatus (só serviços com build)
    selectedJobId: "",
    jobTab: "general",
    jobRuns: [],
    jobReturnView: "",
    jobSection: "",
    async saveJobConfig(jobId) {
      const job = this.jobsById[jobId];
      if (!job) return;
      // Nome e descrição são gravados no cabeçalho: vão como estão agora.
      this.newJobEditId = jobId;
      this.newJobName = job.name;
      this.newJobDescription = job.description || "";
      this.newJobEnabled = !!job.enabled;
      await this.newJobCreate();
    },
    jobNameReadonly: false,
    jobsById: {}, // id -> Job cru (porta de State.jobs_by_id, precisa do
    // record completo pra reenviar em JobUpdate — só `enabled` muda)
    jobLogLines: [],
    jobLogStream: null,
    jobsInflight: {}, // id -> true entre o click em "Rodar agora" e o
    // refreshNow() que segue (trava double-click durante o round-trip da
    // RPC — depois disso o botão passa a refletir `running` do snapshot).

    // Wizard "novo job" (3 passos: projeto → serviço gatilho → form) — mora
    // no store (não num componente de tela) porque duas entradas abrem o
    // MESMO wizard: a tela global "Jobs" e a aba "Jobs" do projeto
    // (equivalente ao new_job_window do cliente iced, aberto por ambos
    // handlers/jobs.luau::open_new_job_window e a aba do projeto). Modal
    // renderizado uma vez em index.html, fora do escopo de qualquer tela.
    showNewJob: false,
    // Janela "Ações do job" (wm.js): todas as ações de uma linha de job num só
    // lugar, porque a lista de botões não cabia na linha. "" = fechada.
    jobEnvJobId: "", // janela "Variáveis do job" (screens/job_env.js): id do job aberto, "" = fechada
    /** Plano de deploy em lote aguardando decisão: { kind: "service"|"project", id, fromDetail, items } ou null. */
    deployPlan: null,
    /** Modal "reordenar serviços": { projectId, ids: [id…] } (ordem em edição) ou null. */
    servicesReorder: null,
    servicesReorderDragId: null,
    servicesReorderOverId: null,
    // Janelas (wm.js) "Novo projeto/Editar projeto" e "Novo serviço": estado no
    // store porque várias telas as abrem (grid de projetos, tela do projeto).
    // `projectWin` = null (fechada) | {} (novo) | {id,name,description} (editar).
    projectWin: null,
    showNewService: false,
    exportWin: null, // janela "Exportar serviço" (screens/service_bundle.js): null | { serviceId }
    // Rede de servidores (screens/network.js): os remotos cadastrados neste daemon (sem token),
    // a janela "Conectar serviço remoto" e o pacote que o "Exportar para cá" entrega ao Importar.
    remoteServers: [],
    // O assistente "Importar de outro servidor": null (fechado) | { serverId?, projectId?, serviceId?, label?, variables?, secrets? }
    importWin: null,
    remoteLinkWin: null, // null | { serviceId?, remoteServerId?, remoteProjectId?, remoteServiceId? }
    pendingImportYaml: "",
    logWin: false, // janela de logs ao vivo do serviço aberto (wm.js)
    newJobStep: "pick_project", // "pick_project" | "pick_service" | "form"
    // Modo edição: preenchido por loadJobForm(id) em vez do fluxo normal — pula
    // pro passo "form" (project_id/trigger_service_id não são editáveis via
    // JobUpdate, então não há passos 1/2). `null` = criando um job novo.
    newJobEditId: null,
    newJobEnabled: true,
    newJobProjectId: "",
    newJobProjectName: "",
    newJobServiceId: "",
    newJobServiceName: "",
    newJobName: "",
    newJobDescription: "",
    newJobCompose: "",
    // Fonte do compose: "compose" (colado, default) | "git" (clona um repo a
    // cada execução, mesmo picker conta→repo→branch da aba Git de serviço —
    // ver newJobSetSourceTab/newJobGitProviderPick/newJobGitRepoPick).
    newJobSourceTab: "compose",
    newJobGitProviderId: "",
    newJobGitProviders: [],
    newJobGitRepos: [],
    newJobGitRepoFullName: "",
    newJobGitBranches: [],
    newJobGitBranch: "",
    newJobComposePath: "docker-compose.yml",
    newJobGitMessage: "",
    newJobMainService: "",
    // Env vars próprias do job — maior precedência (por cima de projeto +
    // serviço gatilho). Blob .env colado, parseado em newJobCreate.
    newJobKind: "manual", // "manual" | "interval" | "daily" | "weekly"
    newJobHours: "6",
    // Uma chave só, "HH:MM": quem edita agora é o <input type="time">.
    // hourMinuteJoin/hourMinuteSplit fazem a ponte com o {hour, minute} do daemon.
    newJobTime: "03:00",
    newJobWeekday: "0",
    newJobError: "",
    newJobSubmitting: false,

    // Modal de logs ao vivo de uma execução de job — mesma razão do wizard
    // acima (aberto tanto da tela Jobs quanto da aba Jobs do projeto).
    jobLogsFor: null,

    // ── Settings (Web Server / Git / Infra as Code) ─────────────────────
    // "" = nenhuma seção: a tela abre vazia e só mostra o que a pessoa escolher.
    settingsTab: "",

    // ── Sincronização do estado com o git (docs/arquivo/plano-backup-estado-em-git.md, Fases 6 e 7) ──
    // O status vem no snapshot (`snap.state_git`); estes campos são só o formulário.
    stateGitMode: "off",
    stateGitRemote: "",
    stateGitBranch: "main",
    stateGitProviderId: "",
    // O repositório escolhido na lista da conta. O endereço já gravado aparece como está até os
    // repositórios chegarem.
    stateGitRepoFullName: "",
    stateGitRepos: [],
    stateGitBranches: [],
    stateGitPickerMessage: "",
    // ── Backups: destino S3 dos backups de dados (docs/arquivo/plano-backup-de-dados-para-s3.md, Fase 1) ──
    // Mesmos nomes de campo da GUI (handlers/data_backup.luau). A chave secreta nunca volta do daemon:
    // o campo fica vazio e, vazio, mantém a que já está gravada.
    backupDestEndpoint: "",
    backupDestRegion: "us-east-1",
    backupDestBucket: "",
    backupDestPrefix: "",
    backupDestPathStyle: true,
    backupDestAccessKey: "",
    backupDestSecretKey: "",
    backupDestConfigured: false,
    backupDestSecretSet: false,
    backupDestRecoveryMissing: false,
    backupDestMessage: "",
    // ── Recuperar este servidor (docs/arquivo/plano-backup-de-dados-para-s3.md, Fase 4) ──
    // Mesmos nomes da GUI (handlers/recover.luau). A chave e o token só vivem no campo: somem ao enviar.
    recoverRemote: "",
    recoverToken: "",
    recoverBranch: "",
    recoverKey: "",
    // Chave de recuperação (Settings → Chave de recuperação). A privada só existe em `recoveryKeyGenerated`
    // logo depois de gerar; nunca é relida do servidor.
    recoveryKeyConfigured: false,
    recoveryKeyPublic: "",
    recoveryKeyConfirmReplace: false,
    recoveryKeyGenerated: null,
    // O que vai no arquivo de recuperação (.rpkit) junto com a chave — começa com o do Git Sync.
    // docs/arquivo/plano-arquivo-de-recuperacao.md; mesmos nomes da GUI (handlers/recovery_key.luau).
    recoveryKeyInfraRemote: "",
    recoveryKeyInfraBranch: "",
    recoveryKeyProviderId: "",
    recoveryKeyWarning: "",
    recoverInfo: { phase: "idle", services: [], projects: 0 },
    recoverTimer: null,
    serverSettingsPublicBase: "",
    serverSettingsEmail: "",
    serverSettingsRegistryDomain: "",
    // Como o daemon os tem; null = não lidos (aí o Salvar não envia nada).
    savedDaemonSettings: null,
    settingsMessage: "",
    // Aba Atualizações (Command::CheckUpdate); mesmos nomes da GUI (handlers/settings.luau).
    updateCurrentVersion: "",
    updateLatestVersion: "",
    // Intervalo da conferência durante a atualização; os testes o encurtam.
    updatePollMs: 5000,
    updateNeedsReload: false,
    updateCheckedAt: "",
    updateCheckedAtLabel: "",
    updateIsAvailable: false,
    updateReleaseUrl: "",
    updateMessage: "",
    updateProgressMessage: "",
    updateIsHelperAvailable: false,
    updateInstallCommand: "curl -fsSL https://raw.githubusercontent.com/antoniofernandodj/rustploy/main/install.sh | sudo sh",
    gitProviders: [],
    gitProviderKind: "gitea", // "gitea" | "github"
    gitProviderMode: "oauth", // "oauth" | "pat"
    gitProviderName: "",
    gitProviderBaseUrl: "",
    gitProviderClientId: "",
    gitProviderClientSecret: "",
    gitProviderPersonalAccessToken: "",
    gitProviderMessage: "",
    gitProviderOauthUrl: "",
    infraDownloadMessage: "",

    // Settings → Manutenção (limpeza automática de Docker) — ver
    // docs/arquivo/plano-limpeza-automatica-docker.md. Porta de handlers/settings.luau
    // (dc_*). `runtimeCleanupLastRunAtRaw` é um campo "mudo" (não exibido, só round-trip):
    // preserva o `last_run_at` real entre saves pra um agendamento
    // IntervalHours não reiniciar a contagem toda vez que o usuário salva.
    runtimeCleanupEnabled: false,
    runtimeCleanupKind: "daily", // "interval" | "daily" | "weekly"
    runtimeCleanupHours: "6",
    runtimeCleanupTime: "03:00",
    runtimeCleanupWeekday: "0",
    runtimeCleanupContainers: false,
    runtimeCleanupImages: false,
    runtimeCleanupImagesAll: false,
    runtimeCleanupVolumes: false,
    runtimeCleanupVolumesAll: false,
    runtimeCleanupNetworks: false,
    runtimeCleanupBuildCache: false,
    runtimeCleanupBuildCacheOlderThanHours: "168",
    runtimeCleanupImagesOlderThanHours: "168",
    runtimeCleanupWarmAfter: true,
    // Lista "aquecer depois da limpeza" (Command::WarmAfterCleanupTargets): serviços com build e jobs,
    // com a escolha de cada um. `null` até o primeiro load. `warmTargetsSaved` guarda o que o daemon
    // devolveu (id -> warm), para o "Salvar" da manutenção mandar só o que mudou.
    warmTargets: null,
    warmTargetsSaved: {},
    runtimeCleanupNextRunLabel: "—",
    runtimeCleanupLastRunAtRaw: null,
    runtimeCleanupLastRunText: t("ainda não rodou"),
    runtimeCleanupRunning: false,
    runtimeCleanupMessage: "",

    get gitProviderRedirect() {
      return oauthRedirectUri(this.serverSettingsPublicBase, this.gitProviderKind);
    },

    // ── Navegação (≈ ctx.view do glacier) ───────────────────────────
    // "deployments" | "projects" | "project" | "service" | "new_service"
    view: "deployments",
    selectedProjectId: null,
    requestedProjectTab: "",
    selectedServiceId: null,

    // Serviço cujo deploy foi disparado DESTA aba (ver applyBusEvent):
    // sobrevive à navegação, ao contrário de `selectedServiceId`.
    deployTrackId: null,
    // service_id → deployment_id do deploy EM VOO daquele serviço, visto num
    // evento não terminal (ou na resposta do DeployStart). Um evento terminal
    // só vale como desfecho se for desse deployment: ver applyBusEvent.
    inFlightDeploymentByService: {},

    // ── Detalhe de serviço aberto ────────────────────────────────────
    serviceDetail: null, // Service (ServiceGet)
    serviceDeployments: [], // Vec<Deployment> (DeployHistory)
    serviceReleases: [], // Vec<Release> (ReleaseList): o "v12" de cada deploy que chegou a Live
    releaseDiff: null, // { release, diff } aberto na janela "Comparar"; null = fechada
    serviceTab: "general",
    infraWizard: false,
    serviceMessage: "",
    serviceLoading: false,
    serviceLogLines: [],
    serviceLogStream: null,
    // `next_before` do LogsHistory: há log mais antigo guardado para carregar (null = não há).
    serviceLogMore: null,
    // Execuções (um container = uma execução) com log guardado: a que a aba mostra ao vivo
    // (`serviceLogShown`, só ela) e as anteriores da lista (`serviceLogExecutions`), com a
    // seleção para "Limpar selecionados" (`serviceLogSelected` = chaves) e a janela de uma
    // execução passada (`serviceLogExecWin` = null | { title, containerIds, lines, more }).
    serviceLogShown: null,
    serviceLogExecutions: [],
    serviceLogSelected: [],
    serviceLogExecWin: null,

    // ── Toasts ────────────────────────────────────────────────────────
    // O par do `toast{ message, kind }` do glacier-ui na GUI desktop: mesmos
    // quatro kinds, mesma duração de 4s, empilhados no canto inferior
    // direito. Existe porque metade das ações da webui só escrevia `*Msg`
    // numa linha da tela — e em quase toda ação bem-sucedida essa linha
    // recebia `""`, ou seja, silêncio total: o único jeito de saber se o
    // clique funcionou era ver a lista mudar.
    //
    // Mensagem de PROGRESSO ("salvando…", "carregando repositórios…")
    // continua inline no `*Msg` da tela. Toast some sozinho; estado, não.
    toasts: [],
    toastSeq: 0,

    toast(message, kind = "info", durationMs = 4000) {
      if (!message) return null;
      const toastId = ++this.toastSeq;
      this.toasts.push({ id: toastId, kind, message: String(message), ms: durationMs });
      setTimeout(() => this.dismissToast(toastId), durationMs);
      return toastId;
    },

    /** Copia `text` e avisa por toast; falha (sem permissão/contexto inseguro) vira toast de erro. */
    async copyText(text, what) {
      try {
        await navigator.clipboard.writeText(text);
        this.toastOk(t`${what} copiado`);
      } catch (e) {
        this.toastError(t`não foi possível copiar o ${what}`);
      }
    },
    toastOk(message) {
      return this.toast(message, "success");
    },
    toastError(message) {
      return this.toast(message, "error");
    },
    toastWarn(message) {
      return this.toast(message, "warning");
    },

    // Desfecho de um rpc num passo só: `okMessage` omitido = sucesso
    // silencioso (a tela já mostra o resultado, um toast seria ruído).
    // Devolve `r.ok` para caber num `if`.
    toastResult(result, okMessage) {
      if (result.ok) {
        if (okMessage) this.toastOk(okMessage);
      } else {
        this.toastError("erro: " + result.error);
      }
      return result.ok;
    },

    dismissToast(toastId) {
      const toastIndex = this.toasts.findIndex((toast) => toast.id === toastId);
      if (toastIndex !== -1) this.toasts.splice(toastIndex, 1);
    },

    serviceNameById(serviceId) {
      const entry = (this.snap?.services || []).find((service) => service.service.id === serviceId);
      return entry?.service?.spec?.name || t("serviço");
    },

    nav(view) {
      this.closeMenuOnPhone();
      this.stopServiceLogs();
      // Settings abre sem seção; quem quer uma direto a escolhe logo depois do nav().
      if (view === "settings" && this.view !== "settings") this.settingsTab = "";
      this.view = view;
      // Settings já carrega a lista de contas Git, como o botão "Refresh git list": a aba Sync
      // depende dela e não pode ficar vazia só porque a pessoa não passou pela aba Git antes.
      if (view === "settings") {
        this.gitProviderRefresh();
        this.backupDestinationLoad();
        this.recoverStatusLoad();
      }
    },

    persistPrefs() {
      savePrefs({
        rememberAccessKey: this.rememberAccessKey,
        accessKey: this.rememberAccessKey ? this.accessKey : undefined,
      });
    },

    async connect() {
      // Sem servidor pra digitar: a webui só existe servida pelo próprio
      // daemon, então a origem da página É o servidor.
      const base = window.location.origin;
      this.persistPrefs();
      this.statusLine = t("conectando…");
      this.error = "";

      // O token de conexão é `host:porta::token` em base64: o token da API sai
      // dele e vai direto como Bearer — sem `/api/login` no meio.
      const decodedKey = decodeAccessKey(this.accessKey);
      if (!decodedKey) {
        this.error = t("isso não é um token de conexão — cole o token de conexão inteiro (base64 de host:porta::token), não só o token da API");
        this.statusLine = t("falha na conexão");
        this.connected = false;
        return;
      }

      const client = new Api(base, decodedKey.token);
      const daemonStatusResponse = await client.rpc("DaemonStatus");
      if (!daemonStatusResponse.ok) {
        this.error = daemonStatusResponse.error;
        this.statusLine = t("falha na conexão");
        this.connected = false;
        return;
      }

      this.api = client;
      this.connected = true;
      this.statusLine = t("conectado");
      this.screen = "shell";
      this.dataLoading = true;
      await this.loadSettings();
      this.openStream();
      // Depois do stream e sem `await`: se o daemon não alcançar o GitHub, a
      // consulta leva até ~15 s, e o painel ao vivo não pode esperar por isso.
      this.updateCheck(false);
    },

    disconnect() {
      this.stopServiceLogs();
      this.stream?.close();
      this.stream = null;
      this.api = null;
      this.snap = null;
      this.connected = false;
      this.screen = "login";
      Alpine.store("notifications").forgetServer();
      this.statusLine = t("desconectado");
      this.view = "deployments";
      this.selectedProjectId = null;
      this.selectedServiceId = null;
      this.serviceDetail = null;
    },

    openStream() {
      this.stream?.close();
      // `patch=1`: depois do primeiro snapshot, só as seções que mudaram (`snapshot_patch`).
      // Um daemon antigo ignora o parâmetro e segue mandando o snapshot inteiro.
      this.stream = openStream(this.api.baseUrl, this.api.token, "/api/events?patch=1&names=runtime", {
        onEvent: (kind, data) => this.onStreamEvent(data),
        onError: (message) => {
          this.statusLine = "stream: " + message;
        },
        onClose: () => {
          this.stream = null;
          if (this.connected) {
            this.statusLine = t("conexão encerrada");
            this.connected = false;
            this.screen = "login";
          }
        },
      });
    },

    onStreamEvent(streamMessage) {
      if (!streamMessage || typeof streamMessage !== "object") return;
      if (streamMessage.kind === "snapshot") this.applySnapshot(streamMessage);
      else if (streamMessage.kind === "snapshot_patch") {
        if (!this.snap) return;
        // Seção trocada inteira; `removed` lista as que sumiram.
        const { kind, removed, ...sections } = streamMessage;
        const merged = { ...this.snap, ...sections };
        for (const name of removed || []) delete merged[name];
        this.applySnapshot(merged);
      } else if (streamMessage.kind === "bus") this.applyBusEvent(streamMessage.event);
    },

    /** Um evento do bus (mesmo formato que stream.luau::apply_bus trata) —
     * unit variants chegam como string crua (ex. "DeployQueueChanged"). */
    applyBusEvent(busEvent) {
      if (busEvent === "DeployQueueChanged") {
        this.refreshNow();
        return;
      }
      if (!busEvent || typeof busEvent !== "object") return;
      if (busEvent.JobWarmChanged) {
        const warmEvent = busEvent.JobWarmChanged;
        if (!warmEvent.warming) {
          const warmedJobName = this.jobsById[warmEvent.job_id]?.name || "job";
          if (warmEvent.success) this.toastOk(t`${warmedJobName} aquecido`);
          else this.toastError(`${warmedJobName}: falha ao aquecer${warmEvent.error ? ` — ${warmEvent.error}` : ""}`);
        }
        this.refreshNow();
      } else if (busEvent.ServiceWarmChanged) {
        const warmEvent = busEvent.ServiceWarmChanged;
        if (!warmEvent.warming && warmEvent.success === false) {
          this.toastError(`falha ao aquecer o serviço${warmEvent.error ? ` — ${warmEvent.error}` : ""}`);
        }
        this.refreshNow();
      } else if (busEvent.RuntimeCleanupCompleted) {
        const cleanupEvent = busEvent.RuntimeCleanupCompleted;
        this.runtimeCleanupRunning = false;
        this.runtimeCleanupLastRunText = runtimeCleanupLastRunSummary({ at: cleanupEvent.at, results: cleanupEvent.results });
        this.runtimeCleanupLastRunAtRaw = cleanupEvent.at;
      } else if (busEvent.ContainerMetrics) {
        const containerMetrics = busEvent.ContainerMetrics;
        if (containerMetrics.service_id) this.metricsById[containerMetrics.service_id] = containerMetrics;
      } else if (busEvent.SystemMetrics) {
        const systemMetrics = busEvent.SystemMetrics;
        // A hora vem do texto, sem `new Date`: ele converteria para o fuso do navegador.
        this.serverClock = /T(\d\d:\d\d:\d\d)/.exec(systemMetrics.server_time || "")?.[1] || "";
        this.hostCpu = `${(systemMetrics.cpu_percent || 0).toFixed(0)}%`;
        this.hostMemory = `${formatBytes(systemMetrics.mem_used_bytes)} / ${formatBytes(systemMetrics.mem_total_bytes)}`;
        this.hostDisk = `${formatBytes(systemMetrics.disk_used_bytes)} / ${formatBytes(systemMetrics.disk_total_bytes)}`;
        this.hostLoad = `${(systemMetrics.load_avg_1 || 0).toFixed(2)} ${(systemMetrics.load_avg_5 || 0).toFixed(2)} ${(systemMetrics.load_avg_15 || 0).toFixed(2)}`;
      } else if (busEvent.DeployStateChanged) {
        // O evento sempre carregou `message` — o MOTIVO da falha (texto do
        // docker build, healthcheck que não passou…) — e nenhum dos dois
        // clientes o lia. Sem isto, a tela do serviço só via a linha do
        // deployment virar `Failed` no snapshot de 2s, sem hipótese nenhuma
        // do porquê. Ver docs/arquivo/plano-erro-de-deploy-invisivel.md.
        //
        // Só o deployment EM VOO conta. Casar só pelo serviço não basta: ao
        // promover o novo deploy o daemon publica `Pruning` para o ANTERIOR
        // (mesmo service_id), o Stop/reconcile publicam `Stopped` para o que
        // estava no ar e religar o serviço publica `Live` para ele. Antes
        // disto o `Pruning` do antigo chegava logo depois do `Live` e a tela
        // ficava em "deploy · Pruning"; parar o serviço virava "deploy: Stopped".
        const deployEvent = busEvent.DeployStateChanged;
        const serviceId = deployEvent.service_id;
        if (!serviceId) return;
        const terminal = deployStateTerminal(deployEvent.state);
        const isInFlight = this.inFlightDeploymentByService[serviceId] === deployEvent.deployment_id;
        if (!terminal || isInFlight) {
          Alpine.store("notifications").trackDeploy(deployEvent, this.serviceNameById(serviceId));
        }
        if (!terminal) {
          this.inFlightDeploymentByService[serviceId] = deployEvent.deployment_id;
        } else if (this.inFlightDeploymentByService[serviceId] === deployEvent.deployment_id) {
          delete this.inFlightDeploymentByService[serviceId];
        } else {
          return; // desfecho de outro deployment (o substituído, o religado…)
        }
        const motivo = shortReason(deployEvent.message);
        if (serviceId === this.selectedServiceId) {
          if (terminal) {
            this.serviceMessage =
              deployEvent.state === "Live"
                ? t("deploy concluído")
                : motivo
                  ? t`deploy falhou: ${motivo}`
                  : t`deploy: ${deployEvent.state}`;
            this.fetchServiceDetail(deployEvent.service_id);
          } else {
            this.serviceMessage = t`deploy · ${deployEvent.state}`;
          }
        }
        // Desfecho do deploy que ESTE usuário disparou, mesmo que ele já
        // tenha saído da tela do serviço — quem manda deployar vai fazer
        // outra coisa enquanto o build roda. O sininho e o aviso do navegador
        // (notifications.js) valem para todo deploy; o toast, só para este.
        if (terminal && serviceId === this.deployTrackId) {
          this.deployTrackId = null;
          const nome = this.serviceNameById(deployEvent.service_id);
          if (deployEvent.state === "Live") {
            this.toastOk(t`${nome}: deploy concluído`);
          } else {
            this.toastError(`${nome}: ${motivo || "deploy " + deployEvent.state}`);
          }
        }
      }
    },

    applySnapshot(snapshot) {
      this.snap = snapshot;
      const daemonStatus = snapshot.status;
      if (daemonStatus) {
        this.daemonVersion = daemonStatus.version || "";
        this.daemonUptime = formatUptime(daemonStatus.uptime_secs);
        this.servicesLabel = `${daemonStatus.services_running || 0}/${daemonStatus.services_total || 0}`;
      }
      const byId = {};
      for (const job of snapshot.jobs || []) byId[job.job.id] = job.job;
      this.jobsById = byId;
      const warmById = {};
      for (const warm of snapshot.service_warm || []) warmById[warm.service_id] = warm;
      this.serviceWarmById = warmById;
      const repoRefs = {};
      for (const repoRef of snapshot.repo_refs || []) repoRefs[repoRef.id] = repoRef;
      this.repoRefsById = repoRefs;
      if (snapshot.update && snapshot.update.checked_at !== this.updateCheckedAt) {
        this.applyUpdateInfo(snapshot.update);
      }
      const notifications = Alpine.store("notifications");
      notifications.trackServer(snapshot.notifications);
      if (snapshot.state_git) notifications.trackGitProblem(this.stateGitAlertMessage);
      notifications.trackRepoProblems(snapshot.repo_refs || [], (repoRef) => repoRefView(repoRef).reason);
      if (this.updateIsAvailable) notifications.trackUpdate(this.updateLatestVersion);
      this.dataLoading = false;
    },

    searchChanged(searchText) {
      this.search = searchText || "";
    },

    async stopAll() {
      if (!confirm(t("Parar todos os serviços? Todos os serviços em execução serão parados agora."))) {
        return;
      }
      if (!this.api) return;
      this.statusLine = t("parando todos…");
      const stopAllManagedResponse = await this.api.rpcChecked("StopAllManaged");
      this.statusLine = stopAllManagedResponse.ok ? t("todos os serviços parados") : t("falha ao parar");
      this.toastResult(stopAllManagedResponse, t("todos os serviços parados"));
    },

    async clearFinished() {
      if (!this.snap) return;
      const deploymentIds = (this.snap.deployments || [])
        .map((deployment) => deployment.deployment)
        .filter((deployment) => deployment.state === "Stopped" || deployment.state === "Failed")
        .map((deployment) => deployment.id);
      if (deploymentIds.length === 0) {
        this.toastWarn(t("nada para limpar"));
        return;
      }
      if (
        !confirm(
          t`Remove do histórico ${deploymentIds.length} deployment(s) em estado Stopped ou Failed, e seus build logs. Ação irreversível.`
        )
      ) {
        return;
      }
      this.deploymentsMessage = t`removendo ${deploymentIds.length} deployment(s)…`;
      let removed = 0,
        failed = 0;
      for (const deploymentId of deploymentIds) {
        const deployDeleteResponse = await this.api.rpcChecked({ DeployDelete: { deployment_id: deploymentId } });
        if (deployDeleteResponse.ok) removed++;
        else failed++;
      }
      this.deploymentsMessage = "";
      if (failed === 0) this.toastOk(t`${removed} deployment(s) removido(s)`);
      else this.toastError(t`${removed} removido(s), ${failed} falharam`);
    },

    async refreshNow() {
      if (!this.api) return;
      const snapshotResponse = await this.api.rpc("Snapshot");
      if (snapshotResponse.ok && snapshotResponse.value && typeof snapshotResponse.value.Snapshot === "string") {
        try {
          this.applySnapshot(JSON.parse(snapshotResponse.value.Snapshot));
        } catch {
          /* snapshot malformado — ignora, o próximo tick de 2s corrige */
        }
      }
    },

    // ── Projects ─────────────────────────────────────────────────────

    async createProject(name, description) {
      if (!name || !name.trim()) return { ok: false, error: t("nome obrigatório") };
      if (isReservedProjectName(name)) return { ok: false, error: reservedProjectNameError(name) };
      const projectCreateResponse = await this.api.rpcChecked({
        ProjectCreate: { name: name.trim(), description: description?.trim() || null },
      });
      if (projectCreateResponse.ok) {
        this.toastOk(t("projeto criado"));
        await this.refreshNow();
      }
      return projectCreateResponse;
    },

    async updateProject(projectId, name, description) {
      // Só se recusa PASSAR a ter um nome do sistema: quem já tinha o nome (o
      // hospedeiro, ou um projeto antigo) continua editável.
      const current = (this.snap?.projects || []).find((project) => project.id === projectId);
      if (isReservedProjectName(name) && !(current && (current.infra_host || isReservedProjectName(current.name)))) {
        const refused = { ok: false, error: reservedProjectNameError(name) };
        this.toastResult(refused, "");
        return refused;
      }
      const projectUpdateResponse = await this.api.rpcChecked({
        ProjectUpdate: { id: projectId, name: name.trim(), description: description?.trim() || null },
      });
      this.toastResult(projectUpdateResponse, t("projeto atualizado"));
      if (projectUpdateResponse.ok) await this.refreshNow();
      return projectUpdateResponse;
    },

    async deleteProject(projectId) {
      if (!confirm(t("Remover este projeto? Só funciona se não houver serviços nele."))) {
        return { ok: false, error: t("cancelado") };
      }
      const projectDeleteResponse = await this.api.rpcChecked({ ProjectDelete: { id: projectId } });
      this.toastResult(projectDeleteResponse, t("projeto removido"));
      if (projectDeleteResponse.ok) {
        await this.refreshNow();
        this.nav("projects");
      }
      return projectDeleteResponse;
    },

    openProject(projectId, tab = "") {
      this.selectedProjectId = projectId;
      this.requestedProjectTab = tab; // quem troca a aba é a tela (project_detail.js)
      this.nav("project");
    },

    async saveProjectEnv(envVars, envComments) {
      const projectEnvSetResponse = await this.api.rpcChecked({
        ProjectEnvSet: {
          project_id: this.selectedProjectId,
          env_vars: envVars,
          env_comments: envComments,
        },
      });
      this.toastResult(projectEnvSetResponse, t("variáveis salvas"));
      if (projectEnvSetResponse.ok) await this.refreshNow();
      return projectEnvSetResponse;
    },

    async addSecret(name, value) {
      if (!name.trim()) return { ok: false, error: t("nome obrigatório") };
      const secretSetResponse = await this.api.rpcChecked({
        SecretSet: { project_id: this.selectedProjectId, name: name.trim(), value },
      });
      this.toastResult(secretSetResponse, t`secret ${name.trim()} salvo`);
      if (secretSetResponse.ok) await this.refreshNow();
      return secretSetResponse;
    },

    async deleteSecret(name) {
      if (!confirm(t`Remover o secret "${name}"? Serviços que o referenciam vão falhar no próximo deploy.`)) {
        return;
      }
      const secretDeleteResponse = await this.api.rpcChecked({
        SecretDelete: { project_id: this.selectedProjectId, name },
      });
      this.toastResult(secretDeleteResponse, t`secret ${name} removido`);
      if (secretDeleteResponse.ok) await this.refreshNow();
    },

    // ── Services ─────────────────────────────────────────────────────

    /** `step` opcional: "import" abre direto no passo Importar (ícone do card). */
    /** `step` "infra": o mesmo wizard, só com banco, broker e armazenamento. */
    openNewService(step) {
      this.infraWizard = step === "infra";
      window.dispatchEvent(new CustomEvent("newservice-reset", { detail: { step } }));
      this.showNewService = true;
    },
    closeNewService() {
      this.showNewService = false;
    },
    async remoteServerRefresh() {
      const listResponse = await this.api?.rpc("RemoteServerList");
      if (listResponse?.ok) this.remoteServers = listResponse.value?.RemoteServers || [];
      return null;
    },
    openImportWin(options) {
      this.importWin = { ...(options || {}) };
    },
    openRemoteLinkWin(options) {
      this.remoteLinkWin = { ...(options || {}) };
    },
    async remoteLinkDelete(serviceId, link) {
      if (!confirm(t`Tirar o remote link para ${link.remote_service_name || link.remote_service_id}? O serviço deixa de receber as variáveis no próximo deploy; o secret local fica.`)) return;
      const deleteResponse = await this.api.rpcChecked({
        RemoteLinkDelete: { service_id: serviceId, remote_server_id: link.remote_server_id, remote_service_id: link.remote_service_id },
      });
      this.toastResult(deleteResponse, t("remote link removido"));
      await this.refreshNow();
    },
    openExportWin(serviceId) {
      this.exportWin = { serviceId };
    },
    closeExportWin() {
      this.exportWin = null;
    },
    openProjectWin(project) {
      this.projectWin = project ? { id: project.id, name: project.name, description: project.description || "" } : {};
    },
    closeProjectWin() {
      this.projectWin = null;
    },

    /** Catálogos do wizard (bancos/brokers/templates) — buscados uma vez ao
     * abrir a tela "Novo serviço" (ver screens/new_service.js). */
    async fetchWizardCatalog(search) {
      const wizardCatalogResponse = await this.api.rpc({ WizardCatalog: { search: search || "" } });
      if (!wizardCatalogResponse.ok || !wizardCatalogResponse.value?.WizardCatalog) return { dbs: [], brokers: [], storages: [], templates: [] };
      const catalog = wizardCatalogResponse.value.WizardCatalog;
      try {
        return {
          dbs: JSON.parse(catalog.dbs),
          brokers: JSON.parse(catalog.brokers),
          // Daemon antigo não manda `storages`: lista vazia em vez de quebrar o catálogo inteiro.
          storages: JSON.parse(catalog.storages || "[]"),
          templates: JSON.parse(catalog.templates),
        };
      } catch {
        return { dbs: [], brokers: [], storages: [], templates: [] };
      }
    },

    /** `req` é o `WizardCreateReq` completo (ver screens/new_service.js) — o
     * daemon (shared::wizard::build_spec) monta o ServiceSpec certo conforme
     * `req.kind`. Usado por Compose/Database/Broker/Template: o backend gera
     * o compose e as env vars corretas (mesma lógica do client iced). */
    async wizardCreate(createRequest) {
      const infra = this.infraWizard;
      const wizardCreateResponse = await this.api.rpcChecked(infra ? { InfraCreate: createRequest } : { WizardCreate: createRequest });
      if (wizardCreateResponse.ok) {
        const item = wizardCreateResponse.value?.Service;
        if (infra && item) {
          const deployResponse = await this.api.rpcChecked({ DeployStart: { service_id: item.id, spec_override: null } });
          if (!deployResponse.ok) this.toastError(deployResponse.error);
        }
        this.toastOk(t("serviço criado"));
        await this.refreshNow();
        this.closeNewService();
        const created = wizardCreateResponse.value?.Service;
        if (created) this.openService(created.id);
        else this.nav("project");
      }
      return wizardCreateResponse;
    },

    /** `source` já é o `ServiceSource` externally-tagged. Usado só pelo tipo
     * "Application" do wizard: diferente dos outros 4 tipos, o
     * `WizardCreateReq` não carrega URL de Git nem imagem de registry — o
     * wizard iced cria um serviço vazio (`Registry{image:""}`) e deixa o
     * usuário preencher depois na aba General. Aqui coletamos a origem já na
     * criação (mais direto), então vamos por `ServiceCreate` puro. */
    async createServiceDirect(name, source, port, domain) {
      const spec = {
        name: name.trim(),
        project_id: this.selectedProjectId,
        source,
        port: Number(port) || 80,
        host_port: null,
        domain: domain?.trim() || null,
        tls_enabled: false,
        env_vars: [],
        env_comments: [],
        volumes: [],
        healthcheck: {
          kind: "None",
          interval_secs: 5,
          timeout_secs: 3,
          retries: 10,
          start_period_secs: 5,
        },
        replicas: 1,
        resources: { cpu_shares: 0, mem_limit_bytes: 0 },
        run_command: null,
        run_args: [],
        product: null,
        domains: [],
      };
      const serviceCreateResponse = await this.api.rpcChecked({ ServiceCreate: spec });
      if (serviceCreateResponse.ok) {
        this.toastOk(t("serviço criado"));
        await this.refreshNow();
        this.closeNewService();
        const created = serviceCreateResponse.value?.Service;
        if (created) this.openService(created.id);
        else this.nav("project");
      }
      return serviceCreateResponse;
    },

    async openService(serviceId) {
      this.selectedServiceId = serviceId;
      this.serviceTab = "general";
      this.serviceMessage = "";
      this.serviceDeployments = [];
      this.serviceReleases = [];
      this.releaseDiff = null;
      this.serviceLoading = true;
      this.nav("service");
      await this.fetchServiceDetail(serviceId);
    },

    async fetchServiceDetail(serviceId) {
      const serviceGetResponse = await this.api.rpc({ ServiceGet: { id: serviceId } });
      if (!serviceGetResponse.ok || !serviceGetResponse.value?.Service) {
        this.serviceMessage = serviceGetResponse.ok ? t("serviço não encontrado") : serviceGetResponse.error;
        this.serviceLoading = false;
        return;
      }
      this.serviceDetail = serviceGetResponse.value.Service;
      const deployHistoryResponse = await this.api.rpc({ DeployHistory: { service_id: serviceId, limit: 30 } });
      this.serviceDeployments = (deployHistoryResponse.ok && deployHistoryResponse.value?.Deployments) || [];
      const releaseListResponse = await this.api.rpc({ ReleaseList: { service_id: serviceId } });
      this.serviceReleases = (releaseListResponse.ok && releaseListResponse.value?.Releases) || [];
      this.serviceLoading = false;
    },

    /** "Comparar": o que um "voltar para esta" mudaria (do declarado agora para a release). */
    async releaseCompare(releaseId) {
      const release = this.serviceReleases.find((candidate) => candidate.id === releaseId);
      const releaseDiffResponse = await this.api.rpcChecked({ ReleaseDiff: { release_id: releaseId } });
      if (releaseDiffResponse.ok && releaseDiffResponse.value?.ReleaseDiff) {
        this.releaseDiff = { release, diff: releaseDiffResponse.value.ReleaseDiff };
      } else {
        this.toastError("erro: " + releaseDiffResponse.error);
      }
      return releaseDiffResponse;
    },

    closeReleaseDiff() {
      this.releaseDiff = null;
    },

    /** "Voltar para esta": sobrescreve a configuração do serviço com a da release e faz o deploy
     * com a imagem dela, sem build. Pede confirmação (é uma sobrescrita). */
    async releaseRollback(releaseId) {
      const release = this.serviceReleases.find((candidate) => candidate.id === releaseId);
      if (!release) return;
      const message = t`Voltar para a v${release.number}?`
        + "\n\n" + t("A configuração do serviço será substituída pela desta release e o deploy usará a imagem dela, sem build. As variáveis do projeto não voltam, e os secrets valem com o valor atual.");
      if (!confirm(message)) return;
      const serviceId = this.selectedServiceId;
      const releaseRollbackResponse = await this.api.rpcChecked({ ReleaseRollback: { release_id: releaseId } });
      if (releaseRollbackResponse.ok) this.deployTrackId = serviceId;
      this.toastResult(releaseRollbackResponse, t`voltando para a v${release.number}`);
      if (releaseRollbackResponse.ok) {
        this.releaseDiff = null;
        await this.fetchServiceDetail(serviceId);
        await this.refreshNow();
      }
      return releaseRollbackResponse;
    },

    async saveServiceSpec(spec, okMessage) {
      const serviceId = this.selectedServiceId;
      const serviceUpdateResponse = await this.api.rpcChecked({ ServiceUpdate: { id: serviceId, spec } });
      if (serviceUpdateResponse.ok) {
        this.toastOk(okMessage || t("salvo"));
        await this.fetchServiceDetail(serviceId);
        await this.refreshNow();
      } else {
        this.toastError("erro: " + serviceUpdateResponse.error);
      }
      return serviceUpdateResponse;
    },

    async deleteService(serviceId) {
      if (!confirm(t("Remover este serviço? Para o container e apaga o histórico. Ação irreversível."))) {
        return;
      }
      const deleteVolumes = this.askDeleteVolumes();
      const deleteBorrowed = await this.askDeleteBorrowed(serviceId);
      const serviceDeleteResponse = await this.api.rpcChecked({
        ServiceDelete: { id: serviceId, delete_volumes: deleteVolumes, delete_external_volumes: deleteBorrowed },
      });
      if (serviceDeleteResponse.ok) {
        await this.refreshNow();
        this.nav("project");
        this.toastOk(t("serviço removido"));
      } else {
        this.toastError(t("erro ao remover: ") + serviceDeleteResponse.error);
      }
    },

    /** Segunda pergunta ao apagar um serviço: os volumes (os dados) vão junto? Cancelar = ficam no
     * servidor, como órfãos na lista de volumes (tela Runtime). */
    /** Terceira pergunta, só se a stack monta volumes emprestados (external): eles já existiam
     * antes dela e só saem com uma escolha própria. */
    async askDeleteBorrowed(serviceId) {
      const volumeListResponse = await this.api.rpc("VolumeList");
      const borrowed = ((volumeListResponse.ok && volumeListResponse.value?.Volumes) || [])
        .filter((volume) => (volume.mounts || []).some((mount) => mount.service_id === serviceId && mount.borrowed))
        .map((volume) => volume.name);
      if (borrowed.length === 0) return false;
      return confirm(t("Apagar também os volumes emprestados?") + "\n\n"
        + t`Este serviço usa volumes que já existiam antes dele (external): ${borrowed.join(", ")}. Apagar = esses dados somem também. Manter = eles ficam no servidor.`
        + "\n\n" + t("OK = apagar os emprestados. Cancelar = manter."));
    },

    askDeleteVolumes() {
      return confirm(t("Apagar também os volumes deste serviço (os dados)?") + "\n\n"
        + t("OK = os dados são apagados, sem volta. Cancelar = os volumes ficam no servidor e aparecem como órfãos na tela Runtime → Volumes."));
    },

    /** Botão "Parar" do card de serviço (grid do projeto) — porta de
     * handlers/projects.luau::svc_stop_id. */
    async stopService(serviceId) {
      if (!confirm(t("Parar serviço? O tráfego para ele será interrompido até um novo deploy."))) {
        return;
      }
      const serviceStopResponse = await this.api.rpcChecked({ ServiceStop: { service_id: serviceId } });
      this.toastResult(serviceStopResponse, t("serviço parado"));
      await this.refreshNow();
    },

    /** Botão "Remover" do card de serviço (grid do projeto) — porta de
     * handlers/projects.luau::stop_delete_service. `ServiceDelete` sozinho
     * NÃO para o container (o handler só apaga linhas do DB e rotas de
     * ingress — ver service_delete.rs), então parar primeiro evita deixar
     * um container órfão rodando fora do controle do rustploy. */
    async stopAndDeleteService(serviceId) {
      const deploymentJobs = (this.snap?.jobs || [])
        .filter((job) => job.job.trigger_service_id === serviceId)
        .map((job) => job.job.name)
        .sort();
      let message = t("O serviço será parado e removido.");
      if (deploymentJobs.length > 0) {
        message += t` Os jobs que dependem dele também serão removidos, com histórico: ${deploymentJobs.join(", ")}.`;
      }
      message += t(" Essa ação não pode ser desfeita.");
      if (!confirm(message)) return;

      const serviceStopResponse = await this.api.rpcChecked({ ServiceStop: { service_id: serviceId } });
      if (!serviceStopResponse.ok) {
        this.toastError(t("erro ao parar: ") + serviceStopResponse.error);
        return;
      }
      const deleteVolumes = this.askDeleteVolumes();
      const deleteBorrowed = await this.askDeleteBorrowed(serviceId);
      const serviceDeleteResponse = await this.api.rpcChecked({
        ServiceDelete: { id: serviceId, delete_volumes: deleteVolumes, delete_external_volumes: deleteBorrowed },
      });
      if (serviceDeleteResponse.ok) this.toastOk(t("serviço parado e removido"));
      else this.toastError(t("erro ao remover: ") + serviceDeleteResponse.error);
      await this.refreshNow();
    },

    /** Atalho "Deploy" do painel "Em execução": dispara o deploy de um serviço
     * sem abrir a tela dele. O desfecho vira toast como no deploy da tela do
     * serviço (`deployTrackId`). */
    async deployServiceFromList(serviceId) {
      await this.requestServiceDeploy(serviceId, false);
    },

    /** Pede o plano (ordem das dependências). Sem dependências além do próprio
     * serviço, deploya direto como sempre; com dependências abre o modal. */
    async requestServiceDeploy(serviceId, fromDetail) {
      const planResponse = await this.api.rpcChecked({
        DeployWithDependenciesPlan: { service_id: serviceId, skip_running: false },
      });
      const items = planResponse.ok ? planResponse.value?.DeployBatch : null;
      if (!items || items.length <= 1) {
        await this.deploySingle(serviceId, fromDetail);
        return;
      }
      this.deployPlan = { kind: "service", id: serviceId, fromDetail, items, skip: [] };
    },

    /** Botão "Deploy" do projeto: sempre mostra a ordem de tudo. */
    async requestProjectDeploy() {
      const projectId = this.selectedProjectId;
      const planResponse = await this.api.rpcChecked({
        ProjectDeployPlan: { project_id: projectId, skip_running: false },
      });
      if (!planResponse.ok) {
        this.toastError("erro: " + planResponse.error);
        return;
      }
      const items = planResponse.value?.DeployBatch || [];
      if (items.length === 0) {
        this.toastWarn(t("Nada para deployar"));
        return;
      }
      this.deployPlan = { kind: "project", id: projectId, fromDetail: false, items, skip: [] };
    },

    /** Abre o modal com os serviços do projeto na ordem atual do daemon. */
    openServicesReorder() {
      const projectId = this.selectedProjectId;
      const ids = ((this.snap && this.snap.services) || [])
        .filter((entry) => entry.service.spec.project_id === projectId)
        .map((entry) => entry.service.id);
      if (ids.length < 2) {
        this.toastWarn(t("Nada para reordenar"));
        return;
      }
      this.servicesReorder = { projectId, ids };
    },

    closeServicesReorder() {
      this.servicesReorder = null;
      this.servicesReorderDragId = null;
      this.servicesReorderOverId = null;
    },

    /** Linhas do modal: id + nome, na ordem em edição. */
    get servicesReorderRows() {
      if (!this.servicesReorder) return [];
      const byId = new Map(((this.snap && this.snap.services) || []).map((entry) => [entry.service.id, entry.service.spec.name]));
      return this.servicesReorder.ids.map((id) => ({ id, name: byId.get(id) || id }));
    },

    /** Move `fromId` para a posição de `toId` (solta A sobre B: A passa a ficar antes de B). */
    servicesReorderMove(fromId, toId) {
      if (!this.servicesReorder || !fromId || fromId === toId) return;
      const ids = this.servicesReorder.ids.filter((id) => id !== fromId);
      ids.splice(ids.indexOf(toId), 0, fromId);
      this.servicesReorder.ids = ids;
    },

    /** Botões ↑/↓: troca com o vizinho (alternativa ao arrastar). */
    servicesReorderStep(id, delta) {
      if (!this.servicesReorder) return;
      const ids = [...this.servicesReorder.ids];
      const from = ids.indexOf(id);
      const to = from + delta;
      if (from < 0 || to < 0 || to >= ids.length) return;
      [ids[from], ids[to]] = [ids[to], ids[from]];
      this.servicesReorder.ids = ids;
    },

    /** "Reordenar": grava no daemon (vai para o project.yml) e os cards se reordenam. */
    async saveServicesReorder() {
      const reorder = this.servicesReorder;
      if (!reorder) return;
      const reorderResponse = await this.api.rpcChecked({
        ProjectServicesReorder: { project_id: reorder.projectId, service_ids: reorder.ids },
      });
      if (this.toastResult(reorderResponse, t("serviços reordenados"))) this.closeServicesReorder();
      await this.refreshNow();
    },

    closeDeployPlan() {
      this.deployPlan = null;
    },

    /** "Confirmar"/"Aceitar": enfileira o lote na ordem do plano. */
    async confirmDeployPlan() {
      const plan = this.deployPlan;
      if (!plan) return;
      const skip = plan.skip || [];
      if (!plan.items.some((item) => item.status === "Queued" && !skip.includes(item.service_id))) {
        this.toastWarn(t("Nada para deployar: todos os serviços foram pulados"));
        return;
      }
      if (!(await this.deployPlanCanSkip(plan, skip))) return;
      this.deployPlan = null;
      const command =
        plan.kind === "project"
          ? { ProjectDeploy: { project_id: plan.id, skip_running: false, skip } }
          : { DeployWithDependencies: { service_id: plan.id, skip_running: false, skip } };
      const batchResponse = await this.api.rpcChecked(command);
      if (batchResponse.ok) {
        const queued = (batchResponse.value?.DeployBatch || []).filter((item) => item.status === "Queued").length;
        this.toastOk(t`deploy na fila: ${queued}`);
      } else {
        this.toastError("erro: " + batchResponse.error);
      }
      if (plan.fromDetail) await this.fetchServiceDetail(plan.id);
      await this.refreshNow();
    },

    /** Um daemon antigo ignora `skip` e faria deploy do que se mandou pular (esta página pode estar
     * aberta desde antes de um rollback). O plano pedido com `skip` mostra se ele entende: os
     * marcados voltam fora da fila. */
    async deployPlanCanSkip(plan, skip) {
      if (!skip.length) return true;
      const planResponse = await this.api.rpcChecked(
        plan.kind === "project"
          ? { ProjectDeployPlan: { project_id: plan.id, skip_running: false, skip } }
          : { DeployWithDependenciesPlan: { service_id: plan.id, skip_running: false, skip } }
      );
      if (!planResponse.ok) {
        this.toastError("erro: " + planResponse.error);
        return false;
      }
      const items = planResponse.value?.DeployBatch || [];
      if (items.some((item) => skip.includes(item.service_id) && item.status === "Queued")) {
        this.toastError(t("Este daemon ainda não sabe pular serviços: atualize-o para usar essa opção. Nada foi deployado."));
        return false;
      }
      return true;
    },

    /** "Só o serviço": ignora as dependências. */
    async deployPlanOnlyService() {
      const plan = this.deployPlan;
      if (!plan) return;
      this.deployPlan = null;
      await this.deploySingle(plan.id, plan.fromDetail);
    },

    /** Texto de uma linha do plano: "1. nome (fora da fila)". */
    deployPlanLine(item, index) {
      return `${index + 1}. ${item.service_name}` + (item.status === "Queued" ? "" : t(" (fora da fila)"));
    },

    async deploySingle(serviceId, fromDetail) {
      if (fromDetail) {
        await this.deployStartNow();
        return;
      }
      const deployStartResponse = await this.api.rpcChecked({ DeployStart: { service_id: serviceId } });
      if (deployStartResponse.ok) this.trackDeployStart(serviceId, deployStartResponse);
      this.toastResult(deployStartResponse, t("deploy iniciado"));
      await this.refreshNow();
    },

    /** Arma o acompanhamento do deploy que esta aba disparou: o desfecho vira
     * toast (`deployTrackId`) e o deployment devolvido já conta como em voo,
     * antes mesmo do primeiro evento chegar. */
    trackDeployStart(serviceId, deployStartResponse) {
      this.deployTrackId = serviceId;
      const deploymentId = deployStartResponse.value?.Deployment?.id;
      if (deploymentId) this.inFlightDeploymentByService[serviceId] = deploymentId;
    },

    async deployStart() {
      await this.requestServiceDeploy(this.selectedServiceId, true);
    },

    async deployStartNow() {
      const serviceId = this.selectedServiceId;
      this.serviceMessage = t("iniciando deploy…");
      const deployStartResponse = await this.api.rpcChecked({ DeployStart: { service_id: serviceId } });
      this.serviceMessage = "";
      // Guarda quem o USUÁRIO mandou deployar: o desfecho (DeployStateChanged)
      // vira toast mesmo que ele já tenha navegado para outra tela — é o par
      // do `State.deploy_track` da GUI desktop.
      if (deployStartResponse.ok) this.trackDeployStart(serviceId, deployStartResponse);
      this.toastResult(deployStartResponse, t("deploy iniciado"));
      await this.fetchServiceDetail(serviceId);
      await this.refreshNow();
    },

    async deployAbort(deploymentId) {
      const deployAbortResponse = await this.api.rpcChecked({ DeployAbort: { deployment_id: deploymentId } });
      this.toastResult(deployAbortResponse, t("deploy cancelado"));
      await this.fetchServiceDetail(this.selectedServiceId);
    },

// (legado: o botão Rollback saiu do cabeçalho do serviço, como na GUI, que nunca o teve;
// o comando continua no daemon e no MCP. Mantido por referência.)
    // async deployRollback() {
    //   if (!confirm(t("Reverter para o deploy anterior?"))) return;
    //   const serviceId = this.selectedServiceId;
    //   const deployRollbackResponse = await this.api.rpcChecked({ DeployRollback: { service_id: serviceId } });
    //   if (deployRollbackResponse.ok) this.deployTrackId = serviceId;
    //   this.toastResult(deployRollbackResponse, t("rollback iniciado"));
    //   await this.fetchServiceDetail(serviceId);
    // },

    async deleteDeployment(deploymentId) {

      if (!confirm(t("Remover deployment?") + "\n\n" + t("O registro do deployment e seus build logs serão removidos. Essa ação não pode ser desfeita."))) return;
      const deployDeleteResponse = await this.api.rpcChecked({ DeployDelete: { deployment_id: deploymentId } });
      this.toastResult(deployDeleteResponse, t("deployment removido"));
      if (deployDeleteResponse.ok) await this.fetchServiceDetail(this.selectedServiceId);
      return deployDeleteResponse;
    },

    // ── Deploy Engine (fila global) ─────────────────────────────────────
    // Porta de handlers/deploy_queue.luau — sem drag-and-drop (só glacier);
    // "↑ topo" e "✕" cobrem furar fila / desistir de um item.

    /** Cancela um deploy que ainda espera na fila — reaproveita DeployAbort
     * (o daemon já trata remoção da fila como caso do abort). */
    async queueCancel(deploymentId) {
      if (!confirm(t("Cancelar este deploy?") + "\n\n" + t("O deploy sai da fila, ou é interrompido se já começou. A versão que está no ar continua."))) return;
      const deployAbortResponse = await this.api.rpcChecked({ DeployAbort: { deployment_id: deploymentId } });
      this.toastResult(deployAbortResponse, t("deploy cancelado"));
      await this.refreshNow();
    },

    async queuePromote(deploymentId) {
      const deployQueuePromoteResponse = await this.api.rpcChecked({ DeployQueuePromote: { deployment_id: deploymentId } });
      this.toastResult(deployQueuePromoteResponse, t("deploy movido para o topo da fila"));
      await this.refreshNow();
    },

    async queueReorder(order) {
      const deployQueueReorderResponse = await this.api.rpcChecked({ DeployQueueReorder: { order } });
      this.toastResult(deployQueueReorderResponse, t("fila reordenada"));
      await this.refreshNow();
    },

    async queueTogglePause() {
      const paused = !!this.snap?.engine?.paused;
      const deployQueuePauseResponse = await this.api.rpcChecked({ DeployQueuePause: { paused: !paused } });
      this.toastResult(deployQueuePauseResponse, paused ? t("fila retomada") : t("fila pausada"));
      await this.refreshNow();
    },

    // ── Docker (host-wide) ──────────────────────────────────────────────
    // Porta de handlers/docker.luau — cada prune/remove segue o mesmo padrão:
    // rpcChecked + toast do desfecho + refreshNow() pra refletir na hora
    // (o snapshot de 2s pegaria de qualquer jeito, mas assim fica imediato).

    /** Toast de um prune, com o Response::PruneResult{count,reclaimed_bytes}
     * quando o daemon o devolve; sem esse payload (algum prune que responde
     * só Ok), mensagem genérica. */
    toastPrune(result) {
      if (!result.ok) return this.toastError("erro: " + result.error);
      const pruneResult = result.value?.PruneResult;
      return this.toastOk(
        pruneResult
          ? t`removidos: ${pruneResult.count} · ${formatBytes(pruneResult.reclaimed_bytes)} liberados`
          : t("limpeza concluída")
      );
    },

    async runtimePruneContainers() {

      if (!confirm(t("Limpar containers parados?") + "\n\n" + t("Todos os containers parados serão removidos (docker container prune). Ação irreversível."))) return;
      const pruneContainersResponse = await this.api.rpcChecked("PruneContainers");
      this.toastPrune(pruneContainersResponse);
      await this.refreshNow();
    },
    async runtimePruneImages() {
      if (!confirm(t("Limpar imagens sem uso?") + "\n\n" + t("As imagens sem uso serão removidas agora. Essa limpeza não pode ser desfeita."))) return;
      const pruneImagesResponse = await this.api.rpcChecked({ PruneImages: { all: this.pruneAllImages } });
      this.toastPrune(pruneImagesResponse);
      await this.refreshNow();
    },
    async runtimePruneBuildCache() {
      if (!confirm(t("Limpar o cache de build?") + "\n\n" + t("O próximo build de cada serviço e job começa do zero e demora mais. Imagens, containers e volumes não são tocados."))) return;
      const pruneResponse = await this.api.rpcChecked("PruneBuildCache");
      if (!pruneResponse.ok) {
        this.toastError("erro: " + pruneResponse.error);
        return;
      }
      const reclaimed = pruneResponse.value?.PruneResult?.reclaimed_bytes || 0;
      this.toastOk(t`cache de build limpo: ${formatBytes(reclaimed)} liberados`);
      await this.refreshNow();
    },
    async runtimePruneVolumes() {
      if (!confirm(t("Limpar volumes sem uso?") + "\n\n" + t("Os volumes sem uso serão removidos agora. Essa limpeza não pode ser desfeita."))) return;
      const pruneVolumesResponse = await this.api.rpcChecked({ PruneVolumes: { all: this.pruneAllVolumes } });
      this.toastPrune(pruneVolumesResponse);
      await this.refreshNow();
    },
    async runtimePruneNetworks() {
      if (!confirm(t("Limpar redes sem uso?") + "\n\n" + t("As redes sem uso serão removidas agora. Essa limpeza não pode ser desfeita."))) return;
      const pruneNetworksResponse = await this.api.rpcChecked("PruneNetworks");
      this.toastPrune(pruneNetworksResponse);
      await this.refreshNow();
    },

    /** Para um container órfão ("removido no git"). O daemon recusa o que ainda pertence a um serviço. */
    async runtimeStopContainer(containerId) {
      if (!confirm(t("Parar container?") + "\n\n" + t("O container será parado (docker stop). Se for de um serviço, ele fica fora do ar até o próximo deploy."))) return;
      const stopContainerResponse = await this.api.rpcChecked({ StopContainer: { id: containerId } });
      this.toastResult(stopContainerResponse, t("parado"));
      if (stopContainerResponse.ok) await this.refreshNow();
    },
    async runtimeRemoveContainer(containerId) {
      if (!confirm(t("Remover container?") + "\n\n" + t("O container parado será removido (docker rm). Ação irreversível."))) return;
      const removeContainerResponse = await this.api.rpcChecked({ RemoveContainer: { id: containerId } });
      this.toastResult(removeContainerResponse, t("removido"));
      if (removeContainerResponse.ok) await this.refreshNow();
    },
    async runtimeRemoveImage(imageId) {
      if (!confirm(t("Remover imagem?") + "\n\n" + t("A imagem será removida (docker rmi). Falha se algum container a referencia."))) return;
      const removeImageResponse = await this.api.rpcChecked({ RemoveImage: { id: imageId } });
      this.toastResult(removeImageResponse, t("removido"));
      if (removeImageResponse.ok) await this.refreshNow();
    },
    async runtimeRemoveVolume(name) {
      if (!confirm(t("Remover volume?") + "\n\n" + t("O volume será removido (docker volume rm). Falha se estiver em uso. Ação irreversível."))) return;
      const removeVolumeResponse = await this.api.rpcChecked({ RemoveVolume: { name } });
      this.toastResult(removeVolumeResponse, t("removido"));
      if (removeVolumeResponse.ok) await this.refreshNow();
    },
    async runtimeRemoveNetwork(networkId) {
      if (!confirm(t("Remover rede?") + "\n\n" + t("A rede será removida (docker network rm). Falha se houver container anexado."))) return;
      const removeNetworkResponse = await this.api.rpcChecked({ RemoveNetwork: { id: networkId } });
      this.toastResult(removeNetworkResponse, t("removido"));
      if (removeNetworkResponse.ok) await this.refreshNow();
    },

    /** Troca a sub-aba Runtime; ao entrar em "registry" busca os tokens (não
     * vêm no snapshot periódico, diferente de repos/containers/imagens). */
    async runtimeSetTab(tab) {
      this.runtimeTab = tab;
      if (tab === "registry") await this.registryRefreshTokens();
    },

    // ── Registry OCI embutido ────────────────────────────────────────────

    async registryOpenRepo(name) {
      this.registrySelectedRepo = name;
      this.registryTagsLoading = true;
      const registryTagListResponse = await this.api.rpc({ RegistryTagList: { repo: name } });
      this.registryTags = (registryTagListResponse.ok && registryTagListResponse.value?.RegistryTags) || [];
      this.registryTagsLoading = false;
    },
    registryCloseRepo() {
      this.registrySelectedRepo = "";
      this.registryTags = [];
    },

    /** Sem rpcChecked de propósito (mesmo comportamento silencioso do Luau —
     * falha aqui não é acionável pelo usuário, só deixa a lista vazia). */
    async registryRefreshTokens() {
      const registryTokenListResponse = await this.api.rpc("RegistryTokenList");
      this.registryTokens = (registryTokenListResponse.ok && registryTokenListResponse.value?.RegistryTokens) || [];
    },

    async registryRemoveTag(tag) {

      if (!confirm(t("Remover tag?") + "\n\n" + t("A tag será removida. Se outra tag apontar pro mesmo manifest (mesma imagem), ela também é removida — o delete é por digest, não por tag. O disco é liberado pelo botão \"Executar GC\". Ação irreversível."))) return;
      const repo = this.registrySelectedRepo;
      const registryTagDeleteResponse = await this.api.rpcChecked({ RegistryTagDelete: { repo, tag } });
      this.toastResult(registryTagDeleteResponse, t`tag ${tag} removida`);
      if (registryTagDeleteResponse.ok) {
        await this.registryOpenRepo(repo);
        await this.refreshNow();
      }
    },
    async registryRemoveRepo(name) {
      if (!confirm(t("Remover repositório?") + "\n\n" + t("Todas as tags e manifests do repositório serão removidos. O disco é liberado pelo botão \"Executar GC\". Ação irreversível."))) return;
      const registryRepoDeleteResponse = await this.api.rpcChecked({ RegistryRepoDelete: { repo: name } });
      this.toastResult(registryRepoDeleteResponse, t`repositório ${name} removido`);
      if (registryRepoDeleteResponse.ok) {
        if (this.registrySelectedRepo === name) this.registryCloseRepo();
        await this.refreshNow();
      }
    },
    async registryGc() {
      const registryGcResponse = await this.api.rpcChecked("RegistryGc");
      if (registryGcResponse.ok) {
        const gcResult = registryGcResponse.value?.RegistryGcResult;
        this.toastOk(
          gcResult
            ? t`GC: ${gcResult.blobs_removed} arquivo(s) removido(s) · ${formatBytes(gcResult.bytes_freed)} liberados`
            : t("GC concluído")
        );
        await this.refreshNow();
      } else {
        this.toastError("erro: " + registryGcResponse.error);
      }
    },
    async registryRetentionSet(config) {
      const registryRetentionSetResponse = await this.api.rpcChecked({ RegistryRetentionSet: { config } });
      this.toastResult(registryRetentionSetResponse, t("retenção salva"));
      if (registryRetentionSetResponse.ok) await this.refreshNow();
    },
    async registryRemoveToken(name) {
      if (!confirm(t("Revogar token?") + "\n\n" + t("Qualquer `docker login`/push/pull usando esse token deixa de funcionar imediatamente. Ação irreversível."))) return;
      const registryTokenRevokeResponse = await this.api.rpcChecked({ RegistryTokenRevoke: { name } });
      this.toastResult(registryTokenRevokeResponse, t`token ${name} revogado`);
      if (registryTokenRevokeResponse.ok) await this.registryRefreshTokens();
    },

    /** Devolve {ok, secret} pro modal de "novo token" — o segredo só existe
     * nesta resposta, nunca mais é recuperável depois. */
    async registryCreateToken(name, scope) {
      const registryTokenCreateResponse = await this.api.rpcChecked({ RegistryTokenCreate: { name, scope } });
      if (!registryTokenCreateResponse.ok) return { ok: false, error: registryTokenCreateResponse.error };
      await this.registryRefreshTokens();
      return { ok: true, secret: registryTokenCreateResponse.value.RegistryTokenCreated.secret };
    },

    // ── Jobs (one-shot) ──────────────────────────────────────────────────
    // Porta de handlers/jobs.luau.

    async jobRunNow(jobId) {
      if (this.jobsInflight[jobId]) return;
      this.jobsInflight[jobId] = true;
      try {
        const jobRunNowResponse = await this.api.rpcChecked({ JobRunNow: { id: jobId } });
        this.toastResult(jobRunNowResponse, t("job disparado"));
        await this.refreshNow();
      } finally {
        delete this.jobsInflight[jobId];
      }
    },

    /** Cancela um job_run em execução (ver docs/arquivo/plano-cancelamento-de-jobs.md):
     * mata o processo `docker compose up` de verdade no daemon, não só a UI.
     * `jobRunId` vem de `j.lastRunId` — enquanto `j.running` só reflete o
     * estado otimista de `jobsInflight` (antes do primeiro refresh confirmar
     * o job_run novo), pode ainda apontar pro run ANTERIOR; o daemon devolve
     * NotFound nesse caso (inofensivo, só a mensagem de erro). */
    async jobRunCancel(jobRunId) {
      if (!confirm(t("Cancelar a execução?") + "\n\n" + t("A execução em andamento será interrompida. O que ela já fez não é desfeito."))) return;
      if (!jobRunId) return;
      const jobRunCancelResponse = await this.api.rpcChecked({ JobRunCancel: { job_run_id: jobRunId } });
      this.toastResult(jobRunCancelResponse, t("cancelamento solicitado"));
      await this.refreshNow();
    },

    /** Reenvia o Job inteiro (só `enabled` inverte) — o daemon não tem um
     * PATCH parcial; mesma limitação do cliente iced. */
    async jobToggle(jobId) {
      const job = this.jobsById[jobId];
      if (!job) {
        this.toastWarn(t("job não encontrado no snapshot atual"));
        return;
      }
      const jobUpdateResponse = await this.api.rpcChecked({
        JobUpdate: {
          id: job.id,
          name: job.name,
          compose: job.compose,
          git_source: job.git_source ?? null,
          main_service: job.main_service,
          env_vars: job.env_vars ?? [],
          env_comments: job.env_comments ?? [],
          enabled: !job.enabled,
          recurrence: job.recurrence,
        },
      });
      this.toastResult(jobUpdateResponse, job.enabled ? t("job desativado") : t("job ativado"));
      await this.refreshNow();
    },

    async jobDelete(jobId) {
      // O daemon tira o job apagado da fila de pré-deploy sem avisar: dizer de quem.
      const losing = (this.snap?.services || [])
        .map((item) => item.service)
        .filter((service) => {
          const spec = service?.spec;
          const queue = spec?.pre_deploy_job_ids?.length ? spec.pre_deploy_job_ids : [spec?.pre_deploy_job_id];
          return queue.includes(jobId);
        })
        .map((service) => service.spec.name);
      let question = t("Remover este job? Ação irreversível.");
      if (losing.length) question += "\n\n" + t("Estes serviços perdem a verificação de pré-deploy: ") + losing.join(", ");
      if (!confirm(question)) return;
      const jobDeleteResponse = await this.api.rpcChecked({ JobDelete: { id: jobId } });
      this.toastResult(jobDeleteResponse, t("job removido"));
      if (jobDeleteResponse.ok && this.view === "job" && this.selectedJobId === jobId) this.jobBack();
      await this.refreshNow();
    },

    /** Aquece o job (baixa as imagens que faltam e popula o cache de build) sem
     * executá-lo. Já quente: o daemon não dispara nada e só avisa. O fim do
     * aquecimento chega depois, em `Event::JobWarmChanged`. */
    async jobWarm(jobId) {
      const jobWarmResponse = await this.api.rpcChecked({ JobWarm: { job_id: jobId } });
      if (!this.toastResult(jobWarmResponse)) return;
      if (jobWarmResponse.value.JobWarmRequested.already_warm) this.toastOk(t("job já está aquecido"));
      else this.toastOk(t("aquecimento iniciado"));
      await this.refreshNow();
    },

    /** Reconstrói o job do zero (`JobWarm` com `force`): rebaixa as imagens e refaz
     * o build sem cache, mesmo com o job quente. Leva minutos e segura a vaga única
     * da fila de jobs, por isso pede confirmação. O fim chega em `Event::JobWarmChanged`. */
    async jobRebuild(jobId) {
      if (!confirm(t("Reconstruir este job do zero (sem cache, com as imagens base rebaixadas)? Pode levar vários minutos e ocupa a fila de jobs enquanto roda."))) return;
      const jobRebuildResponse = await this.api.rpcChecked({ JobWarm: { job_id: jobId, force: true } });
      if (!this.toastResult(jobRebuildResponse)) return;
      this.toastOk(t("reconstrução iniciada"));
      await this.refreshNow();
    },

    /** Aquece o serviço (constrói a imagem para popular o cache de build) sem
     * fazer deploy: o container no ar não muda. Já quente: o daemon não dispara
     * nada e só avisa. O fim chega em `Event::ServiceWarmChanged`; o selo do
     * detalhe acompanha pelo snapshot. */
    async serviceWarm(serviceId) {
      const serviceWarmResponse = await this.api.rpcChecked({ ServiceWarm: { service_id: serviceId } });
      if (!this.toastResult(serviceWarmResponse)) return;
      if (serviceWarmResponse.value.ServiceWarmRequested.already_warm) this.toastOk(t("serviço já está aquecido"));
      else this.toastOk(t("aquecimento iniciado"));
      await this.refreshNow();
    },

    /** Item da barra lateral de quem é o serviço aberto: decidido pelo snapshot, já no clique. */
    get serviceSection() {
      const entry = (this.snap?.services || []).find((item) => item.service.id === this.selectedServiceId);
      const spec = entry?.service?.spec || this.serviceDetail?.spec;
      const hosted = (this.snap?.projects || []).some((project) => project.id === spec?.project_id && project.infra_host);
      return hosted || spec?.shared?.infra ? "infra" : "projects";
    },
    /** Tela de um job; "Voltar" retorna à visão de onde se veio. */
    openJob(jobId) {
      if (this.view !== "job") {
        this.jobReturnView = this.view;
        if (this.view === "project") this.jobSection = "projects";
        else if (this.view === "service") this.jobSection = this.serviceSection;
        else this.jobSection = "schedules";
      }
      this.selectedJobId = jobId;
      this.jobTab = "general";
      this.jobRuns = [];
      this.jobNameReadonly = false;
      this.jobEnvJobId = jobId;
      this.nav("job");
      this.loadJobForm(jobId);
    },
    jobBack() {
      this.nav(this.jobReturnView || "schedules");
    },
    async loadJobRuns(jobId) {
      this.jobTab = "runs";
      const response = await this.api.rpcChecked({ JobRunHistory: { job_id: jobId, limit: 30 } });
      if (jobId === this.selectedJobId) this.jobRuns = response.value?.JobRuns || [];
    },
    async renameJob(jobId, value) {
      const name = value.trim();
      if (!name || name === this.jobsById[jobId]?.name) return;
      const response = await this.api.rpcChecked({ JobRename: { job_id: jobId, name } });
      // Daemon anterior ao `JobRename`: o campo vira só leitura.
      if (!response.ok && String(response.error).includes("unknown variant")) this.jobNameReadonly = true;
      this.toastResult(response, t("Nome do job salvo"));
      await this.refreshNow();
    },
    async describeJob(jobId, value) {
      const description = value.trim();
      if (description === (this.jobsById[jobId]?.description || "").trim()) return;
      const response = await this.api.rpcChecked({ JobDescriptionSet: { job_id: jobId, description } });
      this.toastResult(response, t("Descrição salva"));
      await this.refreshNow();
    },
    /** "+ Novo job" da aba Jobs do serviço: projeto e serviço gatilho já escolhidos. */
    openNewJobForService(service) {
      this.openNewJob();
      this.newJobPickProject(service.spec.project_id, this.projectNameById(service.spec.project_id));
      this.newJobPickService(service.id, service.spec.name);
    },
    projectNameById(projectId) {
      return (this.snap?.projects || []).find((project) => project.id === projectId)?.name || "";
    },

    /** `payload` = { project_id, trigger_service_id, name, compose,
     * main_service, recurrence }. */
    async jobCreate(payload) {
      const jobCreateResponse = await this.api.rpcChecked({ JobCreate: payload });
      if (jobCreateResponse.ok) await this.refreshNow();
      return jobCreateResponse;
    },

    // ── Wizard "novo job" (ver campos no bloco de estado acima) ──────────
    // Porta de new_job_window.luau — mesmos passos e mesma validação.

    get newJobProjects() {
      return this.snap?.projects || [];
    },
    /** Serviços do projeto escolhido — já em memória (snap.services), sem
     * re-fetch (diferente do Luau, que precisa pré-semear a janela isolada). */
    get newJobServicesFiltered() {
      return (this.snap?.services || []).filter(
        (service) => service.service.spec.project_id === this.newJobProjectId
      );
    },

    openNewJob() {
      this.showNewJob = true;
      this.newJobStep = "pick_project";
      this.newJobEditId = null;
      this.newJobEnabled = true;
      this.newJobProjectId = "";
      this.newJobProjectName = "";
      this.newJobServiceId = "";
      this.newJobServiceName = "";
      this.newJobName = "";
      this.newJobDescription = "";
      this.newJobCompose = "";
      this.newJobSourceTab = "compose";
      this.newJobGitProviderId = "";
      this.newJobGitProviders = [];
      this.newJobGitRepos = [];
      this.newJobGitRepoFullName = "";
      this.newJobGitBranches = [];
      this.newJobGitBranch = "";
      this.newJobComposePath = "docker-compose.yml";
      this.newJobGitMessage = "";
      this.newJobMainService = "";
      this.newJobKind = "manual";
      this.newJobHours = "6";
      this.newJobTime = "03:00";
      this.newJobWeekday = "0";
      this.newJobError = "";
    },
    closeNewJob() {
      this.showNewJob = false;
      // A tela do job usa o mesmo formulário: devolve a ele o job aberto.
      if (this.view === "job") this.loadJobForm(this.selectedJobId);
    },
    newJobPickProject(projectId, name) {
      this.newJobProjectId = projectId;
      this.newJobProjectName = name;
      this.newJobStep = "pick_service";
    },
    newJobPickService(serviceId, name) {
      this.newJobServiceId = serviceId;
      this.newJobServiceName = name;
      this.newJobStep = "form";
    },
    newJobPickNoService() {
      this.newJobServiceId = "";
      this.newJobServiceName = t("nenhum (autônomo)");
      this.newJobStep = "form";
    },
    newJobBack() {
      // Modo edição: não há passos 1/2 pra voltar (project_id/
      // trigger_service_id não são editáveis via JobUpdate) — fecha o modal.
      if (this.newJobEditId) {
        this.closeNewJob();
        return;
      }
      if (this.newJobStep === "form") this.newJobStep = "pick_service";
      else if (this.newJobStep === "pick_service") this.newJobStep = "pick_project";
    },

    // ── Fonte do compose: aba "Compose" x aba "Git" (picker conta→repo→branch) ──
    // Porta de njob_source/njob_git_provider_pick/njob_git_repo_pick do
    // cliente iced (new_job_window.luau) — mesma resolução, sem a limitação
    // de janela isolada (aqui é só um fetch preguiçoso na primeira troca de aba).
    async newJobSetSourceTab(kind) {
      this.newJobSourceTab = kind;
      if (kind === "git" && this.newJobGitProviders.length === 0) {
        this.newJobGitMessage = t("carregando contas…");
        const gitProviderListResponse = await this.api.rpc("GitProviderList");
        if (gitProviderListResponse.ok && gitProviderListResponse.value?.GitProviders) {
          this.newJobGitProviders = gitProviderListResponse.value.GitProviders;
          this.newJobGitMessage = "";
        } else {
          this.newJobGitMessage = t("erro ao listar contas conectadas");
        }
      }
    },
    async newJobGitProviderPick(providerId) {
      this.newJobGitProviderId = providerId || "";
      this.newJobGitRepoFullName = "";
      this.newJobGitRepos = [];
      this.newJobGitBranches = [];
      if (!this.newJobGitProviderId) return;
      this.newJobGitMessage = t("carregando repositórios…");
      const gitRepoListResponse = await this.api.rpc({ GitRepoList: { provider_id: this.newJobGitProviderId } });
      if (gitRepoListResponse.ok && gitRepoListResponse.value?.GitRepos) {
        this.newJobGitRepos = gitRepoListResponse.value.GitRepos;
        this.newJobGitMessage = t`${gitRepoListResponse.value.GitRepos.length} repositório(s)`;
      } else {
        this.newJobGitMessage = t("erro ao listar repositórios");
      }
    },
    async newJobGitRepoPick(fullName) {
      if (!fullName) return;
      this.newJobGitRepoFullName = fullName;
      const repo = this.newJobGitRepos.find((newJobGitRepo) => newJobGitRepo.full_name === fullName);
      if (repo?.default_branch) this.newJobGitBranch = repo.default_branch;
      this.newJobGitBranches = [];
      if (!this.newJobGitProviderId) return;
      this.newJobGitMessage = t("carregando branches…");
      const gitBranchListResponse = await this.api.rpc({
        GitBranchList: { provider_id: this.newJobGitProviderId, repo_full_name: fullName },
      });
      if (gitBranchListResponse.ok && gitBranchListResponse.value?.GitBranches) {
        this.newJobGitBranches = withBranch(gitBranchListResponse.value.GitBranches, this.newJobGitBranch);
        this.newJobGitMessage = "";
      } else {
        this.newJobGitMessage = t("erro ao listar branches");
      }
    },

    /** Monta `recurrence` (Option<Recurrence>, externally-tagged) a partir
     * de newJobKind. */
    buildNewJobRecurrence() {
      if (this.newJobKind === "interval") {
        return { IntervalHours: Math.max(1, Number(this.newJobHours) || 1) };
      }
      const [hora, minuto] = hourMinuteSplit(this.newJobTime);
      if (this.newJobKind === "daily") {
        return { Daily: { hour: hora, minute: minuto } };
      }
      if (this.newJobKind === "weekly") {
        return {
          Weekly: {
            weekday: Number(this.newJobWeekday) || 0,
            hour: hora,
            minute: minuto,
          },
        };
      }
      return null;
    },

    async newJobCreate() {
      if (!this.newJobName.trim() || !this.newJobMainService.trim()) {
        this.newJobError = t("nome e main service são obrigatórios");
        return;
      }
      let compose = "";
      let gitSource = null;
      if (this.newJobSourceTab === "git") {
        const branch = this.newJobGitBranch.trim();
        if (!this.newJobGitRepoFullName || !branch) {
          this.newJobError = t("selecione repositório e branch");
          return;
        }
        const composePath = this.newJobComposePath.trim() || "docker-compose.yml";
        const repo = this.newJobGitRepos.find((newJobGitRepo) => newJobGitRepo.full_name === this.newJobGitRepoFullName);
        if (!repo?.clone_url) {
          this.newJobError = t("não foi possível resolver a URL do repositório — selecione de novo");
          return;
        }
        gitSource = {
          provider_id: this.newJobGitProviderId || null,
          url: repo.clone_url,
          branch,
          username: null,
          credentials: null,
          compose_path: composePath,
        };
        const saved = this.newJobEditId ? this.jobsById[this.newJobEditId]?.git_source : null;
        if (saved && saved.url === gitSource.url) {
          gitSource.username = saved.username ?? null;
          gitSource.credentials = saved.credentials ?? null;
        }
      } else {
        compose = this.newJobCompose;
        if (!compose.trim()) {
          this.newJobError = t("cole o docker-compose.yml do job");
          return;
        }
      }
      this.newJobError = "";
      this.newJobSubmitting = true;
      // As envs e os secrets do job têm tela própria (screens/job_env.js), que grava direto no daemon:
      // aqui a criação vai sem envs e a edição reenvia as atuais (não pode apagar o que ela gravou).
      const current = this.newJobEditId ? this.jobsById[this.newJobEditId] : null;
      const envVars = current?.env_vars ?? [];
      const envComments = current?.env_comments ?? [];
      let saveResponse;
      if (this.newJobEditId) {
        saveResponse = await this.api.rpcChecked({
          JobUpdate: {
            id: this.newJobEditId,
            name: this.newJobName.trim(),
            description: this.newJobDescription.trim(),
            compose,
            git_source: gitSource,
            main_service: this.newJobMainService.trim(),
            env_vars: envVars,
            env_comments: envComments,
            enabled: this.newJobEnabled,
            recurrence: this.buildNewJobRecurrence(),
          },
        });
        if (saveResponse.ok) await this.refreshNow();
      } else {
        saveResponse = await this.jobCreate({
          project_id: this.newJobProjectId,
          // "" (não null) = job autônomo — Command::JobCreate::trigger_service_id
          // é String simples no protocolo (não Option<String>); o handler no
          // daemon é quem converte "" → None (job_create.rs).
          trigger_service_id: this.newJobServiceId || "",
          name: this.newJobName.trim(),
          description: this.newJobDescription.trim(),
          compose,
          git_source: gitSource,
          main_service: this.newJobMainService.trim(),
          env_vars: envVars,
          env_comments: envComments,
          recurrence: this.buildNewJobRecurrence(),
        });
      }
      this.newJobSubmitting = false;
      if (saveResponse.ok) {
        this.toastOk(this.newJobEditId ? t("job atualizado") : t("job criado"));
        // Criado: abre a tela do job (as variáveis e os secrets ficam nela).
        const createdJobId = this.newJobEditId ? "" : saveResponse.value?.Job?.id;
        this.closeNewJob();
        if (createdJobId) {
          await this.refreshNow();
          this.openJob(createdJobId);
        }
      } else {
        this.newJobError = saveResponse.error;
      }
    },

    /** Preenche o formulário da aba Geral da tela do job. */
    async loadJobForm(jobId) {
      const job = this.jobsById[jobId];
      if (!job) return;
      this.openNewJob();
      this.showNewJob = false;
      this.newJobEditId = jobId;
      this.newJobStep = "form";
      this.newJobName = job.name || "";
      this.newJobDescription = job.description || "";
      this.newJobMainService = job.main_service || "";
      this.newJobEnabled = !!job.enabled;

      const recurrence = job.recurrence;
      if (recurrence?.IntervalHours != null) {
        this.newJobKind = "interval";
        this.newJobHours = String(recurrence.IntervalHours);
      } else if (recurrence?.Daily) {
        this.newJobKind = "daily";
        this.newJobTime = hourMinuteJoin(recurrence.Daily.hour, recurrence.Daily.minute);
      } else if (recurrence?.Weekly) {
        this.newJobKind = "weekly";
        this.newJobWeekday = String(recurrence.Weekly.weekday);
        this.newJobTime = hourMinuteJoin(recurrence.Weekly.hour, recurrence.Weekly.minute);
      } else {
        this.newJobKind = "manual";
      }

      if (job.git_source) {
        this.newJobSourceTab = "git";
        this.newJobCompose = "";
        this.newJobGitBranch = job.git_source.branch || "";
        this.newJobComposePath = job.git_source.compose_path || "docker-compose.yml";
        this.newJobGitProviderId = job.git_source.provider_id || "";
        if (this.newJobGitProviderId) {
          // O modal já está visível neste ponto (showNewJob=true lá em cima)
          // — sem esta mensagem os selects de repo/branch ficam vazios,
          // sem nenhuma explicação, durante os 2-3 round-trips abaixo.
          this.newJobGitMessage = t("carregando repositórios…");
          const gitProviderListResponse = await this.api.rpc("GitProviderList");
          if (gitProviderListResponse.ok && gitProviderListResponse.value?.GitProviders) this.newJobGitProviders = gitProviderListResponse.value.GitProviders;
          const gitRepoListResponse = await this.api.rpc({ GitRepoList: { provider_id: this.newJobGitProviderId } });
          if (gitRepoListResponse.ok && gitRepoListResponse.value?.GitRepos) {
            this.newJobGitRepos = gitRepoListResponse.value.GitRepos;
            const match = this.newJobGitRepos.find((repo) =>
              // Pelo ID, quando há: a URL gravada pode ser de antes de um rename.
              job.git_source.repo_id && repo.id ? repo.id === job.git_source.repo_id : repo.clone_url === job.git_source.url);
            this.newJobGitRepoFullName = match?.full_name || "";
            if (this.newJobGitRepoFullName) {
              this.newJobGitMessage = t("carregando branches…");
              const gitBranchListResponse = await this.api.rpc({
                GitBranchList: {
                  provider_id: this.newJobGitProviderId,
                  repo_full_name: this.newJobGitRepoFullName,
                },
              });
              if (gitBranchListResponse.ok && gitBranchListResponse.value?.GitBranches) this.newJobGitBranches = withBranch(gitBranchListResponse.value.GitBranches, this.newJobGitBranch);
            }
          }
          this.newJobGitMessage = "";
        }
      } else {
        this.newJobSourceTab = "compose";
        this.newJobCompose = job.compose || "";
      }
    },

    openJobLogs(jobRunId) {
      this.jobLogsFor = jobRunId;
      this.startJobLogs(jobRunId);
    },
    closeJobLogs() {
      this.jobLogsFor = null;
      this.stopJobLogs();
    },

    /** Logs ao vivo de UMA execução de job — mesmo par seed+SSE de
     * startServiceLogs/stopServiceLogs, apontando pro endpoint dedicado de
     * job run (gêmeo do de serviço: mesmo framing bus_batch). */
    async startJobLogs(jobRunId) {
      this.stopJobLogs();
      const seed = await this.api.rpc({ GetJobLogs: { job_run_id: jobRunId } });
      this.jobLogLines = ((seed.ok && seed.value?.JobLogs) || []).map(this.cleanLogEntry);
      this.jobLogStream = openStream(
        this.api.baseUrl,
        this.api.token,
        `/api/jobs/runs/${jobRunId}/logs`,
        {
          onEvent: (_kind, data) => {
            if (data?.kind === "bus_batch" && Array.isArray(data.events)) {
              for (const event of data.events) {
                const line = event?.JobLogLine;
                if (line) this.jobLogLines.push(this.cleanLogEntry(line));
              }
              const MAX = 2000;
              if (this.jobLogLines.length > MAX) {
                this.jobLogLines.splice(0, this.jobLogLines.length - MAX);
              }
            }
          },
        }
      );
    },
    stopJobLogs() {
      this.jobLogStream?.close();
      this.jobLogStream = null;
    },

    // ── Settings ──────────────────────────────────────────────────────────
    // Porta de handlers/settings.luau + a load_settings() de connection.luau.
    // Buscado uma vez na conexão (não a cada snapshot — senão apagaria o que
    // o usuário está digitando nos formulários).

    async loadSettings() {
      this.savedDaemonSettings = null;
      const getDaemonSettingsResponse = await this.api.rpc("GetDaemonSettings");
      if (getDaemonSettingsResponse.ok && getDaemonSettingsResponse.value?.DaemonSettings) {
        const settings = getDaemonSettingsResponse.value.DaemonSettings;
        this.serverSettingsPublicBase = settings.public_base_url || "";
        this.serverMcpHttpsUrl = settings.mcp_https_url || "";
        this.serverSettingsEmail = settings.acme_email || "";
        this.serverSettingsRegistryDomain = settings.registry_domain || "";
        this.savedDaemonSettings = {
          email: this.serverSettingsEmail,
          registryDomain: this.serverSettingsRegistryDomain,
        };
      }
      // Montada da sessão (origem + token que acabaram de funcionar), igual à
      // GUI — não do `public_base_url` do daemon, que pode não ser o endereço
      // pelo qual este navegador chega.
      this.serverAccessKey = this.api.token ? encodeAccessKey(this.api.baseUrl, this.api.token) : "";
      this.serverMcpCommand =
        "claude mcp add --transport http --scope user rustploy " + this.api.baseUrl + "/mcp" +
        (this.api.token ? ' --header "Authorization: Bearer ' + this.api.token + '"' : "");
      this.serverMcpCommandCodex =
        '[mcp_servers.rustploy]\nurl = "' + this.api.baseUrl + '/mcp"' +
        (this.api.token ? '\nhttp_headers = { Authorization = "Bearer ' + this.api.token + '" }' : "");
      this.serverMcpCommandGemini =
        "gemini mcp add --transport http --scope user " +
        (this.api.token ? '--header "Authorization: Bearer ' + this.api.token + '" ' : "") +
        "rustploy " + this.api.baseUrl + "/mcp";
      await this.gitProviderRefresh();
      await this.runtimeCleanupLoad();
    },

    // Pergunta ao daemon se há release mais nova (Command::CheckUpdate: só leitura,
    // com cache de horas no daemon por causa do limite de 60 req/h do GitHub).
    // `force` ignora o cache — o daemon ainda espaça consultas forçadas em ~1 min.
    async updateCheck(force) {
      this.updateMessage = t("verificando…");
      const updateCheckResponse = await this.api.rpcChecked({ CheckUpdate: { force } });
      if (!updateCheckResponse.ok) {
        // Sem GitHub, limite de consultas, `enabled = false`: o texto do daemon já diz
        // a causa. Mantém a última resposta boa na tela.
        this.updateMessage = String(updateCheckResponse.error);
        return;
      }
      const updateInfo = updateCheckResponse.value?.UpdateInfo;
      if (!updateInfo) {
        this.updateMessage = t("resposta inesperada do daemon");
        return;
      }
      this.applyUpdateInfo(updateInfo);
      await this.updateLoadProgress();
    },

    // Preenche a aba Atualizações e o selo com um `UpdateInfo`. Vem do `CheckUpdate` ou do
    // campo `update` do snapshot, que traz a última consulta (inclusive a periódica do
    // daemon); `updateCheckedAt` evita reescrever a tela a cada snapshot sem novidade.
    applyUpdateInfo(updateInfo) {
      this.updateCheckedAt = updateInfo.checked_at;
      this.updateCurrentVersion = updateInfo.current_version;
      this.updateLatestVersion = updateInfo.latest_version;
      this.updateIsAvailable = updateInfo.is_update_available;
      this.updateReleaseUrl = updateInfo.release_url;
      this.updateCheckedAtLabel = dateDayMonthHourMinute(updateInfo.checked_at);
      this.updateMessage = updateInfo.is_update_available
        ? t("Há uma versão nova: ") + updateInfo.latest_version
        : t("Você está na versão mais recente.");
    },

    // Texto do que o daemon sabe sobre a atualização em curso ou a última tentativa
    // (Command::UpdateStatus). Mesmas frases da GUI (handlers/settings.luau).
    updateProgressText(updateProgress) {
      const target = updateProgress.target_version;
      const message = updateProgress.message || "";
      switch (updateProgress.stage) {
        case "Downloading":
          return t("Atualizando… ") + message;
        case "Installing":
          return t("Instalando") + (target ? " " + target : "") + t("… o daemon vai reiniciar.");
        case "RollingBack":
          return t("Revertendo… o daemon vai reiniciar.");
        case "Succeeded":
          return t("Atualizado") + (target ? t(" para ") + target : "") + ".";
        case "Failed":
          return t("A atualização falhou: ") + message;
        case "RolledBack":
          return t("A atualização foi revertida: ") + message;
        default:
          return "";
      }
    },

    // Busca o estado da atualização; devolve o `stage` (ou `null` se o daemon não respondeu,
    // por exemplo enquanto reinicia).
    async updateLoadProgress() {
      const updateStatusResponse = await this.api.rpc("UpdateStatus");
      const updateProgress = updateStatusResponse.ok ? updateStatusResponse.value?.UpdateProgress : null;
      if (!updateProgress) return null;
      this.updateIsHelperAvailable = updateProgress.is_helper_available;
      this.updateProgressMessage = this.updateProgressText(updateProgress);
      return updateProgress.stage;
    },

    // Atualiza o daemon pelo app (Command::ApplyUpdate). A confirmação diz o que vai acontecer;
    // se há deploy em andamento o daemon recusa e a pessoa decide de novo.
    async updateApply() {
      if (
        !confirm(
          t("O daemon baixa a versão ") + this.updateLatestVersion + t(", confere a assinatura e a instala. ") +
            t("Ele reinicia (os containers dos serviços continuam rodando) e esta tela fica sem resposta por ") +
            t("alguns segundos. Um snapshot do banco é guardado antes.")
        )
      ) {
        return;
      }
      this.updateProgressMessage = t("pedindo a atualização…");
      let applyResponse = await this.api.rpcChecked({ ApplyUpdate: { allow_active_deploys: false } });
      if (!applyResponse.ok && String(applyResponse.error).includes(t("deploy em andamento"))) {
        if (!confirm(t("Atualizar agora interrompe o deploy que está rodando ou na fila. Atualizar mesmo assim?"))) {
          this.updateProgressMessage = "";
          return;
        }
        applyResponse = await this.api.rpcChecked({ ApplyUpdate: { allow_active_deploys: true } });
      }
      if (!applyResponse.ok) {
        this.updateProgressMessage = String(applyResponse.error);
        this.toastError(String(applyResponse.error));
        return;
      }
      this.toastOk(t("Atualização iniciada"));
      await this.updateFollowProgress();
    },

    // Acompanha a atualização a cada 5 s, até um estado final. O daemon reinicia no meio: as
    // consultas que falham nesse intervalo são esperadas e só mostram "reiniciando". A versão nova
    // aparece assim que ele volta, sem esperar a consulta ao GitHub.
    async updateFollowProgress() {
      const finalStages = ["Succeeded", "Failed", "RolledBack"];
      let finalStage = null;
      for (let attempt = 0; attempt < 60 && !finalStages.includes(finalStage); attempt++) {
        await new Promise((resolve) => setTimeout(resolve, this.updatePollMs));
        finalStage = await this.updateLoadProgress();
        if (finalStage === null) this.updateProgressMessage = t("reiniciando o daemon…");
        else await this.updateShowRunningVersion();
      }
      if (finalStage === "Succeeded" || finalStage === "RolledBack") {
        await this.updateCheck(false);
        this.toastOk(finalStage === "Succeeded" ? t("Daemon atualizado") : t("Versão anterior restaurada"));
      } else if (finalStage === null) {
        this.updateProgressMessage = t("O daemon não voltou a responder em 5 minutos; confira o servidor.");
      }
    },

    /** A versão que o daemon diz ter agora. Se mudou, esta página ainda é a da versão anterior:
     * a tela oferece recarregar. */
    async updateShowRunningVersion() {
      const statusResponse = await this.api.rpc("DaemonStatus");
      const version = statusResponse.ok ? statusResponse.value?.DaemonStatus?.version : null;
      if (!version || version === this.daemonVersion) return;
      this.daemonVersion = version;
      this.updateCurrentVersion = version;
      if (version === this.updateLatestVersion) {
        this.updateIsAvailable = false;
        this.updateMessage = t("Você está na versão mais recente.");
      }
      this.updateNeedsReload = true;
      await this.refreshNow();
    },

    // Volta os binários para os do backup da última atualização (Command::UpdateRollback).
    async updateRollback() {
      if (
        !confirm(
          t("Restaura os binários do backup da última atualização e reinicia o daemon. O banco não é ") +
            t("revertido: se a versão nova migrou o esquema, o snapshot guardado antes da atualização ") +
            t("fica no diretório do banco.")
        )
      ) {
        return;
      }
      this.updateProgressMessage = t("revertendo…");
      const rollbackResponse = await this.api.rpcChecked("UpdateRollback");
      if (!rollbackResponse.ok) {
        this.updateProgressMessage = String(rollbackResponse.error);
        this.toastError(String(rollbackResponse.error));
        return;
      }
      this.toastOk(t("Reversão iniciada"));
      await this.updateFollowProgress();
    },

    async updateCheckNow() {
      await this.updateCheck(true);
    },

    // ── Sincronização do estado com o git ───────────────────────────────────────────────────

    get stateGitStatus() {
      return this.snap?.state_git || null;
    },

    /** O que está em claro (ou parece) no estado; vem no snapshot. Nunca traz valores. */
    get stateGitAuditFindings() {
      return this.snap?.infra_audit || [];
    },

    /** Texto do aviso do topo, ou "" quando está tudo bem. */
    get stateGitAlertMessage() {
      const status = this.stateGitStatus;
      if (!status || status.mode === "off") return "";
      if (status.paused_reason) return t("Sincronização com o git pausada: o histórico divergiu. Abra Settings → Sincronização.");
      if (status.incoming_rejected) {
        const shortSha = (status.incoming_rejected.sha || "").slice(0, 7);
        return t`Um commit do repositório foi recusado (${shortSha}). Abra Settings → Sincronização.`;
      }
      if (status.blocked_by_plaintext > 0) {
        return t`Commits suspensos: ${status.blocked_by_plaintext} valor(es) em claro. Abra Settings → Sincronização.`;
      }
      return "";
    },

    /** A situação do repositório de um serviço ou job, pronta para a tela. */
    repoRef(id) {
      return repoRefView(this.repoRefsById[id]);
    },

    /** Faixa do topo: quem o próximo deploy não vai conseguir clonar ("" = ninguém). */
    get repoAlertMessage() {
      const broken = Object.values(this.repoRefsById).filter((repoRef) => repoRef.health === "Broken");
      if (!broken.length) return "";
      const names = broken.map((repoRef) => repoRef.name).join(", ");
      return t`Repositório inacessível em ${names}. O próximo deploy vai falhar.`;
    },

    /** "dd/mm HH:MM:SS" local de um instante RFC 3339 do status, ou "—". */
    stateGitTimeLabel(isoTimestamp) {
      return isoTimestamp ? dateDayMonthHourMinuteSecond(isoTimestamp) : "—";
    },

    /** O serviço mudou por um commit externo e ainda não foi redeployado. */
    stateGitPendingDeploy(serviceId) {
      return (this.stateGitStatus?.pending_deploy || []).includes(serviceId);
    },

    /** Abre a aba da sincronização e carrega o formulário a partir do status atual. */
    stateGitOpen() {
      this.nav("settings");
      this.settingsTab = "gitsync";
      this.stateGitFormLoad();
    },

    // ── Chave de recuperação ─────────────────────────────────────────────
    // Plano: docs/arquivo/plano-chave-de-recuperacao.md.

    /** Abre a aba (usada pelos avisos de "sem chave" em Backups e Sincronização). */
    recoveryKeyOpen() {
      this.nav("settings");
      this.settingsTab = "recoverykey";
      this.recoveryKeyLoad();
    },

    async recoveryKeyLoad() {
      const statusResponse = await this.api?.rpc("RecoveryKeyStatus");
      const info = statusResponse?.ok ? statusResponse.value?.RecoveryKey : null;
      if (!info) return;
      this.recoveryKeyConfigured = info.configured === true;
      this.recoveryKeyPublic = info.public_key || "";
      if (!this.recoveryKeyInfraRemote) this.recoveryKeyInfraRemote = this.stateGitRemote || "";
      if (!this.recoveryKeyInfraBranch) this.recoveryKeyInfraBranch = this.stateGitBranch || "";
      if (!this.recoveryKeyProviderId) this.recoveryKeyProviderId = this.stateGitProviderId || "";
    },

    /** O que falta para gerar o arquivo, ou "" — o daemon confere de novo (e recusa antes de trocar a
     * chave); isto só poupa a ida. Porta de handlers/recovery_key.luau::missing_field. */
    recoveryKeyMissingField() {
      const remote = this.recoveryKeyInfraRemote.trim();
      if (!remote) return t("informe o repositório da infra");
      const localRemote = remote.startsWith("file://") || remote.startsWith("/");
      if (!localRemote && !remote.startsWith("https://")) {
        return t("o repositório da infra precisa ser https://… (endereços SSH, git@…, não são aceitos)");
      }
      if (!localRemote && !this.recoveryKeyProviderId) return t("escolha a conta Git cujo token vai no arquivo");
      return "";
    },

    /** Gera a chave, baixa o arquivo de recuperação na hora (pasta de downloads do navegador) e mostra a
     * privada uma vez. */
    async recoveryKeyGenerate() {
      const replace = this.recoveryKeyConfigured;
      if (replace && !this.recoveryKeyConfirmReplace) return;
      const missing = this.recoveryKeyMissingField();
      if (missing) {
        this.toastError(missing);
        return;
      }
      const generateResponse = await this.api.rpcChecked({
        RecoveryKeyGenerate: {
          replace,
          infra_remote: this.recoveryKeyInfraRemote.trim(),
          infra_branch: this.recoveryKeyInfraBranch.trim() || null,
          provider_id: this.recoveryKeyProviderId || null,
        },
      });
      if (!generateResponse.ok) {
        this.toastResult(generateResponse, "");
        return;
      }
      const generated = generateResponse.value.RecoveryKeyGenerated;
      this.recoveryKeyConfigured = true;
      this.recoveryKeyPublic = generated.public_key;
      this.recoveryKeyConfirmReplace = false;
      this.recoveryKeyGenerated = {
        private_key: generated.private_key,
        filename: generated.suggested_filename,
        file_base64: generated.file_base64 || "",
      };
      this.recoveryKeyWarning = generated.warning || "";
      this.recoveryKeySaveAgain();
      // os avisos de "sem chave" das abas Backups e Sincronização somem sem recarregar
      this.backupDestRecoveryMissing = false;
      if (this.stateGitStatus) this.stateGitStatus.recovery_configured = true;
    },

    /** Baixa (de novo) o arquivo de recuperação: o daemon o manda em base64 dentro do JSON. */
    recoveryKeySaveAgain() {
      const generated = this.recoveryKeyGenerated;
      if (!generated?.file_base64) return;
      this.downloadBytesFile(generated.filename, base64ToBytes(generated.file_base64));
    },

    /** "Já guardei": esquece a privada da memória da página. */
    recoveryKeyDismiss() {
      if (!confirm(t("Fechar a chave de recuperação?") + "\n\n" + t("A chave privada não será mostrada de novo. Confirme que você já a guardou num lugar seguro."))) return;
      this.recoveryKeyGenerated = null;
      this.recoveryKeyWarning = "";
    },

    /** Baixa bytes como arquivo (binário: o arquivo de recuperação). */
    downloadBytesFile(filename, bytes) {
      const url = URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = filename;
      document.body.appendChild(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      this.toastOk(t`baixado pelo navegador: ${filename}`);
    },

    /** Baixa um texto como arquivo (o navegador grava na pasta de downloads). Só o navegador sabe o
     * caminho final, então avisamos "baixado pelo navegador", sem prometer um caminho. */
    downloadTextFile(filename, contents, type = "text/plain") {
      const url = URL.createObjectURL(new Blob([contents], { type }));
      const link = document.createElement("a");
      link.href = url;
      link.download = filename;
      document.body.appendChild(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      this.toastOk(t`baixado pelo navegador: ${filename}`);
    },

    // ── Recuperar este servidor ──────────────────────────────────────────

    /** Lê em que ponto a recuperação está e, enquanto roda, repolla a cada 3 s. */
    async recoverStatusLoad() {
      clearTimeout(this.recoverTimer);
      const statusResponse = await this.api?.rpc("ServerRecoverStatus");
      const info = statusResponse?.ok ? statusResponse.value?.ServerRecover : null;
      if (info) this.recoverInfo = info;
      if (this.recoverInfo.phase === "running" && this.settingsTab === "recover") {
        this.recoverTimer = setTimeout(() => this.recoverStatusLoad(), 3000);
      }
    },

    /** "Carregar arquivo de recuperação": lê o `.rpkit` escolhido e preenche repositório, branch, token e
     * chave. Porta de handlers/recover.luau::recover_load_kit. */
    async recoverLoadKit(file) {
      if (!file) return;
      let kit;
      try {
        kit = decodeRecoveryKit(new Uint8Array(await file.arrayBuffer()));
      } catch (error) {
        this.recoverInfo = { ...this.recoverInfo, message: error.message };
        this.toastError(error.message);
        return;
      }
      this.recoverRemote = kit.infra_remote;
      this.recoverBranch = kit.infra_branch;
      this.recoverToken = kit.infra_token;
      this.recoverKey = kit.private_key;
      const message = t`arquivo de recuperação de ${kit.server || "?"} (${kit.created_at.slice(0, 10)}) carregado: confira e restaure`;
      this.recoverInfo = { ...this.recoverInfo, message };
      this.toastOk(message);
    },

    /** Passo 1: traz a infra do git, recifra os segredos e lista o que foi achado. Não toca em dado. */
    async recoverStart() {
      const startResponse = await this.api.rpcChecked({
        ServerRecoverStart: {
          remote: this.recoverRemote.trim(),
          token: this.recoverToken.trim(),
          branch: this.recoverBranch.trim() || null,
          recovery_key: this.recoverKey.trim(),
        },
      });
      // a chave e o token saem da tela e da memória do navegador, deu certo ou não
      this.recoverKey = "";
      this.recoverToken = "";
      if (startResponse.ok && startResponse.value?.ServerRecover) {
        this.recoverInfo = startResponse.value.ServerRecover;
        this.toastOk(t("infraestrutura restaurada; confira o resumo"));
      } else {
        this.toastError("erro: " + startResponse.error);
      }
    },

    /** Passo 2: restaura os dados e sobe os serviços na ordem das dependências (em segundo plano). */
    async recoverRun() {
      if (!confirm(t("Restaurar os dados do S3 e subir os serviços agora?"))) return;
      const runResponse = await this.api.rpcChecked("ServerRecoverRun");
      if (this.toastResult(runResponse, t("recuperação iniciada"))) await this.recoverStatusLoad();
    },

    async recoverCancel() {

      if (!confirm(t("Cancelar a recuperação?") + "\n\n" + t("A recuperação do servidor será interrompida e os passos que ainda não rodaram não serão feitos."))) return;
      const cancelResponse = await this.api.rpcChecked("ServerRecoverCancel");
      if (cancelResponse.ok && cancelResponse.value?.ServerRecover) this.recoverInfo = cancelResponse.value.ServerRecover;
      this.toastResult(cancelResponse, t("recuperação cancelada"));
    },

    /** Rótulo de cada etapa de um serviço. */
    recoverStepLabel(step) {
      const labels = {
        pending: t("aguardando"),
        restoring: t("restaurando dados"),
        starting: t("subindo"),
        ready: t("pronto"),
        blocked: t("bloqueado"),
        failed: t("falhou"),
      };
      return labels[step] || step;
    },

    // ── Backups: destino S3 ──────────────────────────────────────────────

    /** O que a tela digitou, no formato do `BackupDestination` do protocolo. */
    backupDestinationDraft() {
      return {
        endpoint: this.backupDestEndpoint.trim(),
        region: this.backupDestRegion.trim(),
        bucket: this.backupDestBucket.trim(),
        prefix: this.backupDestPrefix.trim(),
        path_style: this.backupDestPathStyle,
        access_key: this.backupDestAccessKey.trim(),
        secret_key: this.backupDestSecretKey || null,
      };
    },

    /** Espalha o que o daemon devolveu (sem a chave secreta) no formulário. */
    backupDestinationApply(view) {
      this.backupDestConfigured = view.configured === true;
      this.backupDestSecretSet = view.secret_set === true;
      this.backupDestRecoveryMissing = view.recovery_configured !== true;
      this.backupDestSecretKey = "";
      if (view.configured) {
        this.backupDestEndpoint = view.endpoint || "";
        this.backupDestRegion = view.region || "";
        this.backupDestBucket = view.bucket || "";
        this.backupDestPrefix = view.prefix || "";
        this.backupDestPathStyle = view.path_style === true;
        this.backupDestAccessKey = view.access_key || "";
      }
    },

    async backupDestinationLoad() {
      const getResponse = await this.api?.rpc("BackupDestinationGet");
      const view = getResponse?.ok ? getResponse.value?.BackupDestination : null;
      if (view) this.backupDestinationApply(view);
    },

    async backupDestinationSave() {
      this.backupDestMessage = t("salvando…");
      const setResponse = await this.api.rpcChecked({ BackupDestinationSet: { destination: this.backupDestinationDraft() } });
      if (setResponse.ok && setResponse.value?.BackupDestination) {
        this.backupDestinationApply(setResponse.value.BackupDestination);
        this.backupDestMessage = t("destino salvo");
        this.toastOk(t("Destino de backup salvo"));
      } else {
        this.backupDestMessage = "erro: " + setResponse.error;
        this.toastError("erro: " + setResponse.error);
      }
    },

    /** Grava, lê e apaga um objeto pequeno no S3, com o que está na tela (não precisa salvar antes). */
    async backupDestinationTest() {
      this.backupDestMessage = t("testando a conexão…");
      const testResponse = await this.api.rpcChecked({ BackupDestinationTest: { destination: this.backupDestinationDraft() } });
      this.backupDestMessage = testResponse.ok ? t("conexão funcionando") : "erro: " + testResponse.error;
      this.toastResult(testResponse, t("Conexão com o S3 funcionando"));
    },

    async backupDestinationClear() {
      if (!confirm(t("Remover o destino de backup? Os backups que já estão no S3 continuam lá. Os próximos não serão enviados até você configurar outro destino."))) return;
      const clearResponse = await this.api.rpcChecked("BackupDestinationClear");
      if (clearResponse.ok) {
        this.backupDestConfigured = false;
        this.backupDestSecretSet = false;
        this.backupDestSecretKey = "";
        this.backupDestMessage = t("destino removido");
      }
      this.toastResult(clearResponse, t("Destino de backup removido"));
    },

    stateGitFormLoad() {
      const status = this.stateGitStatus;
      if (status) {
        this.stateGitMode = status.mode || "off";
        this.stateGitRemote = status.remote || "";
        this.stateGitBranch = status.branch || "main";
        this.stateGitProviderId = status.provider_id || "";
        this.stateGitRepoFullName = this.stateGitRemote;
        this.stateGitBranches = this.stateGitBranch ? [{ name: this.stateGitBranch }] : [];
        if (this.stateGitProviderId) this.stateGitLoadRepos();
      }
      this.gitProviderRefresh();
      return this.stateGitAuditRefresh();
    },

    stateGitProviderPick(providerId) {
      this.stateGitProviderId = providerId || "";
      return this.stateGitLoadRepos();
    },

    /** Os repositórios da conta. O já configurado, se for um deles, passa a aparecer pelo nome. */
    async stateGitLoadRepos() {
      this.stateGitRepos = [];
      if (!this.stateGitProviderId) return;
      this.stateGitPickerMessage = t("carregando repositórios…");
      const reposResponse = await this.api.rpc({ GitRepoList: { provider_id: this.stateGitProviderId } });
      const repos = reposResponse.ok ? reposResponse.value?.GitRepos : null;
      if (!repos) {
        this.stateGitPickerMessage = t("erro ao listar repositórios");
        return;
      }
      this.stateGitRepos = repos;
      this.stateGitPickerMessage = t`${repos.length} repositório(s)`;
      const current = repos.find((repo) => repo.clone_url === this.stateGitRemote);
      if (current) {
        this.stateGitRepoFullName = current.full_name;
        await this.stateGitLoadBranches(this.stateGitBranch);
      }
    },

    async stateGitRepoPick(fullName) {
      const repo = this.stateGitRepos.find((candidate) => candidate.full_name === fullName);
      if (!repo) return;
      this.stateGitRepoFullName = fullName;
      this.stateGitRemote = repo.clone_url;
      // Repositório vazio não tem branch nenhuma: o daemon cria esta.
      await this.stateGitLoadBranches(repo.default_branch || "main");
    },

    async stateGitLoadBranches(chosen) {
      this.stateGitBranches = withBranch([], chosen);
      this.stateGitBranch = chosen;
      this.stateGitPickerMessage = t("carregando branches…");
      const branchesResponse = await this.api.rpc({
        GitBranchList: { provider_id: this.stateGitProviderId, repo_full_name: this.stateGitRepoFullName },
      });
      const branches = branchesResponse.ok ? branchesResponse.value?.GitBranches : null;
      if (branches) this.stateGitBranches = withBranch(branches, chosen);
      this.stateGitPickerMessage = branches ? "" : t("erro ao listar branches");
    },

    /** A auditoria vem no snapshot: atualizar é reler o snapshot. */
    stateGitAuditRefresh() {
      return this.refreshNow();
    },

    async stateGitConfigure() {
      const configureResponse = await this.api.rpcChecked({
        StateGitConfigure: {
          mode: this.stateGitMode,
          remote: this.stateGitRemote.trim() || null,
          branch: this.stateGitBranch.trim() || null,
          provider_id: this.stateGitProviderId || null,
        },
      });
      this.toastResult(configureResponse, t("sincronização configurada"));
      await this.refreshNow();
      await this.stateGitAuditRefresh();
    },

    /** Limpa a configuração do sync (modo off, sem repositório/branch/conta). O remoto e o histórico não são apagados. */
    async stateGitClear() {
      if (
        !confirm(
          t(
            "Limpar a configuração da sincronização? O servidor deixa de commitar e de empurrar o estado. O repositório remoto e o histórico já gravado não são apagados; dá para configurar de novo depois.",
          ),
        )
      ) {
        return;
      }
      const clearResponse = await this.api.rpcChecked({ StateGitConfigure: { mode: "off" } });
      if (clearResponse.ok) {
        this.stateGitMode = "off";
        this.stateGitRemote = "";
        this.stateGitBranch = "main";
        this.stateGitProviderId = "";
        this.stateGitRepoFullName = "";
        this.stateGitRepos = [];
        this.stateGitBranches = [];
        this.stateGitPickerMessage = "";
      }
      this.toastResult(clearResponse, t("configuração da sincronização limpa"));
      await this.refreshNow();
      await this.stateGitAuditRefresh();
    },

    /** Há algo gravado para limpar: modo ligado, repositório ou conta. */
    get stateGitConfigured() {
      const status = this.stateGitStatus;
      return !!status && (status.mode !== "off" || !!status.remote || !!status.provider_id);
    },

    async stateGitSyncNow() {
      const syncResponse = await this.api.rpcChecked("StateGitSyncNow");
      this.toastResult(syncResponse, t("sincronizado"));
      await this.refreshNow();
    },

    /** Depois de resolver à mão por SSH: o daemon relê a pasta e valida antes de voltar a andar. */
    async stateGitResume() {
      const resumeResponse = await this.api.rpcChecked("StateGitResume");
      // Retomar relê a pasta e reavalia: se o histórico continua divergido, ele pausa de novo.
      if (resumeResponse.ok && resumeResponse.value?.StateGit?.paused_reason) {
        this.toastWarn(t("o histórico continua divergido"));
      } else {
        this.toastResult(resumeResponse, t("sincronização retomada"));
      }
      await this.refreshNow();
    },

    /** Resolve a divergência descartando um dos lados (com cópia de segurança do descartado). */
    async stateGitResolve(choice) {
      const question =
        choice === "UseRemote"
          ? t("Usar o do repositório? O que só o servidor tem será descartado (fica salvo numa branch rustploy-backup/local-… no servidor).")
          : t("Usar o do servidor? O que só o repositório tem será sobrescrito (fica salvo numa branch rustploy-backup/remote-… no próprio repositório).");
      if (!confirm(question)) return;
      const resolveResponse = await this.api.rpcChecked({ StateGitResolve: { choice } });
      this.toastResult(resolveResponse, t("divergência resolvida"));
      await this.refreshNow();
    },

    /** Esquece a marca "removido no git" (a pessoa decidiu manter o que ainda roda, ou já limpou). */
    async stateGitDismissRemoval(removalId) {
      if (!confirm(t("Esquecer este aviso?") + "\n\n" + t("A marca de removido no git sai da lista. Nada é apagado no servidor nem no repositório."))) return;
      const dismissResponse = await this.api.rpcChecked({ StateGitDismissRemoval: { id: removalId } });
      this.toastResult(dismissResponse);
      await this.refreshNow();
    },

    /** Onde se edita o que a auditoria achou: { kind, id, tab }, ou null se o dono não está no
     * snapshot (contas Git, item excluído). O achado só traz os nomes. Espelha
     * `audit_target` da GUI (presentation/state_git.luau). */
    stateGitFindingTarget(finding) {
      const project = (this.snap?.projects || []).find((item) => item.name === finding.project);
      if (!project) return null;
      const isEnv = finding.what.startsWith("env ");
      const isSecret = finding.what.startsWith("secret ");
      const isCompose = finding.what.startsWith("compose:");
      if (finding.scope === "projeto") {
        return { kind: "project", id: project.id, tab: isEnv ? "env" : isSecret ? "secrets" : "databases" };
      }
      const entry = (this.snap?.services || []).find(
        ({ service }) => service.spec.project_id === project.id && finding.scope === `serviço ${service.spec.name}`
      );
      if (entry) {
        return { kind: "service", id: entry.service.id, tab: isEnv || isSecret ? "environment" : isCompose ? "general" : "deployments" };
      }
      const summary = (this.snap?.jobs || []).find(
        ({ job }) => job.project_id === project.id && finding.scope === `job ${job.name}`
      );
      return summary ? { kind: "job", id: summary.job.id, tab: isEnv || isSecret ? "env" : "general" } : null;
    },

    async stateGitOpenFinding(finding) {
      const target = this.stateGitFindingTarget(finding);
      if (!target) return;
      if (target.kind === "project") {
        this.openProject(target.id, target.tab);
      } else if (target.kind === "job") {
        this.openJob(target.id);
        this.jobTab = target.tab;
      } else {
        const opening = this.openService(target.id);
        this.serviceTab = target.tab;
        await opening;
      }
    },

    /** Marca/desmarca uma suspeita da auditoria como "não é segredo" (certezas não podem). */
    async stateGitAllowFinding(finding, allowed) {
      const allowResponse = await this.api.rpcChecked({
        InfraAuditAllow: { project: finding.project, scope: finding.scope, what: finding.what, allowed },
      });
      this.toastResult(allowResponse);
      await this.stateGitAuditRefresh();
    },

    async settingsSave() {
      const email = this.serverSettingsEmail.trim();
      const registryDomain = this.serverSettingsRegistryDomain.trim();
      const saved = this.savedDaemonSettings;
      if (!saved) {
        this.settingsMessage = t("As configurações do servidor não foram lidas. Reconecte antes de salvar.");
        return;
      }
      // Campo vazio apaga o valor no daemon (desliga o ACME ou despublica o registry).
      const clears = (!email && saved.email) || (!registryDomain && saved.registryDomain);
      if (clears && !confirm(t("Um campo vazio apaga o valor gravado: sem e-mail, o servidor para de emitir certificados; sem domínio, o registry deixa de ser publicado."))) {
        return;
      }
      this.settingsMessage = t("salvando…");
      const setDaemonSettingsResponse = await this.api.rpcChecked({
        SetDaemonSettings: {
          acme_email: email || null,
          registry_domain: registryDomain || null,
        },
      });
      this.settingsMessage = "";
      if (setDaemonSettingsResponse.ok) this.savedDaemonSettings = { email, registryDomain };
      this.toastResult(setDaemonSettingsResponse, t("configurações salvas"));
    },

    async gitProviderRefresh() {
      const gitProviderListResponse = await this.api.rpc("GitProviderList");
      this.gitProviders = (gitProviderListResponse.ok && gitProviderListResponse.value?.GitProviders) || [];
    },

    /** Mesmas validações de handlers/settings.luau::gp_connect: GitHub cai
     * pro github.com se a Base URL vier vazia (só existe pra Enterprise);
     * Gitea sempre exige Base URL. Client id+secret OU PAT, conforme gitProviderMode. */
    async gitProviderConnect() {
      this.gitProviderOauthUrl = "";
      const isGithub = this.gitProviderKind === "github";
      const kindWire = isGithub ? "Github" : "Gitea";
      const label = isGithub ? "GitHub" : "Gitea";
      let base = this.gitProviderBaseUrl.trim();
      if (!base) {
        if (isGithub) base = "https://github.com";
        else {
          this.toastWarn(t("informe a Base URL do Gitea"));
          return;
        }
      }
      const name = this.gitProviderName.trim() || label;
      const isOauth = this.gitProviderMode !== "pat";
      let providerCommand;
      if (isOauth) {
        const clientId = this.gitProviderClientId.trim();
        const csec = this.gitProviderClientSecret || "";
        if (!clientId || !csec.trim()) {
          this.toastWarn(t("Client ID e Client Secret são obrigatórios"));
          return;
        }
        providerCommand = {
          GitProviderCreate: {
            kind: kindWire,
            name,
            base_url: base,
            auth_mode: "OAuth",
            oauth_client_id: clientId,
            oauth_client_secret: csec,
            pat: null,
          },
        };
      } else {
        const personalAccessToken = this.gitProviderPersonalAccessToken || "";
        if (!personalAccessToken.trim()) {
          this.toastWarn(t("informe o Personal Access Token"));
          return;
        }
        providerCommand = {
          GitProviderCreate: {
            kind: kindWire,
            name,
            base_url: base,
            auth_mode: "Pat",
            oauth_client_id: null,
            oauth_client_secret: null,
            pat: personalAccessToken,
          },
        };
      }
      this.gitProviderMessage = t("conectando…");
      const rpcResponse = await this.api.rpc(providerCommand);
      if (!rpcResponse.ok || !rpcResponse.value?.GitProviderInfo) {
        this.gitProviderMessage = "";
        this.toastError("erro: " + (rpcResponse.ok ? t("resposta inesperada") : rpcResponse.error));
        return;
      }
      const providerId = rpcResponse.value.GitProviderInfo.id;
      if (isOauth) {
        // OAuth precisa de round-trip no navegador — diferente do Luau (que só
        // linkava por não saber abrir o browser), aqui abrimos direto.
        const gitOAuthStartResponse = await this.api.rpc({ GitOAuthStart: { provider_id: providerId } });
        if (gitOAuthStartResponse.ok && gitOAuthStartResponse.value?.OAuthUrl) {
          this.gitProviderOauthUrl = gitOAuthStartResponse.value.OAuthUrl;
          this.gitProviderMessage = t("autorize a janela aberta e depois clique em Atualizar");
          window.open(gitOAuthStartResponse.value.OAuthUrl, "_blank");
        } else {
          this.gitProviderMessage = t("provider criado; inicie o OAuth manualmente");
        }
      } else {
        this.gitProviderMessage = "";
        this.toastOk(t`conta ${label} conectada`);
      }
      this.gitProviderName = "";
      this.gitProviderBaseUrl = "";
      this.gitProviderClientId = "";
      this.gitProviderClientSecret = "";
      this.gitProviderPersonalAccessToken = "";
      await this.gitProviderRefresh();
    },

    /** Quem (serviço ou job) ainda clona com esta conta, como "projeto/nome" — do snapshot. Sem a conta,
     * o próximo deploy deles falha no clone. O daemon também recusa a remoção (`InUse`) sem `force`. */
    gitProviderUsers(providerId) {
      const services = (this.snap?.services || [])
        .filter((entry) => entry.service?.spec?.source?.Git?.provider_id === providerId)
        .map((entry) => `${entry.project_name}/${entry.service.spec.name}`);
      const projectNames = Object.fromEntries((this.snap?.projects || []).map((project) => [project.id, project.name]));
      const jobs = (this.snap?.jobs || [])
        .map((summary) => summary.job)
        .filter((job) => job?.git_source?.provider_id === providerId)
        .map((job) => `${projectNames[job.project_id] || job.project_id}/${job.name} (job)`);
      return [...services, ...jobs].sort();
    },

    async gitProviderDelete(providerId) {
      const users = this.gitProviderUsers(providerId);
      if (users.length) {
        const count = users.length;
        const list = users.join(", ");
        if (!confirm(t`Esta conta é usada por ${count} item(ns): ${list}. Sem ela, eles deixam de conseguir clonar o repositório até serem reapontados para outra conta (aba General → Git de cada serviço). Remover mesmo assim?`)) return;
      }
      else if (!confirm(t("Remover a conta Git?") + "\n\n" + t("A conta será removida deste servidor. Nenhum serviço ou job a usa hoje."))) return;
      const gitProviderDeleteResponse = await this.api.rpcChecked({ GitProviderDelete: { id: providerId, force: users.length > 0 } });
      this.gitProviderMessage = "";
      this.toastResult(gitProviderDeleteResponse, t("provider removido"));
      await this.gitProviderRefresh();
    },

    /** "Baixar infra": o daemon devolve os mesmos arquivos que o `state_git` grava no repositório
     * (secrets como `ENC[age:…]`); aqui só viram um `.zip` e descem pelo navegador. */
    async infraDownload() {
      this.infraDownloadMessage = t("baixando…");
      const infraDownloadResponse = await this.api.rpcChecked("InfraDownload");
      if (!infraDownloadResponse.ok || !infraDownloadResponse.value?.InfraFiles) {
        const reason = infraDownloadResponse.ok ? t("resposta inesperada") : infraDownloadResponse.error;
        this.infraDownloadMessage = "erro: " + reason;
        this.toastError("erro: " + reason);
        return;
      }
      const zipName = "rustploy-infra.zip";
      const zipUrl = URL.createObjectURL(buildZip(infraDownloadResponse.value.InfraFiles));
      const link = document.createElement("a");
      link.href = zipUrl;
      link.download = zipName;
      document.body.appendChild(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(zipUrl), 10000);
      this.infraDownloadMessage = t("baixado como ") + zipName;
      this.toastOk(t("Infra baixada"));
    },

    // ── Settings → Manutenção (limpeza automática de Docker) ────────────
    // Porta de handlers/settings.luau (dc_*) — ver
    // docs/arquivo/plano-limpeza-automatica-docker.md. Config é um singleton do
    // daemon, carregada/salva inteira a cada Get/Set.

    /** Recorrência (Option<Recurrence>, externally-tagged) → campos do
     * formulário — mesmo formato do unpack usado ao editar um Job (acima,
     * perto de `newJobKind`). */
    runtimeCleanupApplyConfig(config) {
      this.runtimeCleanupEnabled = !!config.enabled;
      this.runtimeCleanupContainers = !!config.containers;
      this.runtimeCleanupImages = !!config.images;
      this.runtimeCleanupImagesAll = !!config.images_all;
      this.runtimeCleanupVolumes = !!config.volumes;
      this.runtimeCleanupVolumesAll = !!config.volumes_all;
      this.runtimeCleanupNetworks = !!config.networks;
      this.runtimeCleanupBuildCache = !!config.build_cache;
      this.runtimeCleanupBuildCacheOlderThanHours = String(config.build_cache_older_than_hours ?? 168);
      this.runtimeCleanupImagesOlderThanHours = String(config.images_older_than_hours ?? 168);
      this.runtimeCleanupWarmAfter = config.warm_after_cleanup ?? true;
      const recurrence = config.recurrence;
      if (recurrence && recurrence.IntervalHours != null) {
        this.runtimeCleanupKind = "interval";
        this.runtimeCleanupHours = String(recurrence.IntervalHours);
      } else if (recurrence && recurrence.Weekly) {
        this.runtimeCleanupKind = "weekly";
        this.runtimeCleanupTime = hourMinuteJoin(recurrence.Weekly.hour, recurrence.Weekly.minute);
        this.runtimeCleanupWeekday = String(recurrence.Weekly.weekday);
      } else if (recurrence && recurrence.Daily) {
        this.runtimeCleanupKind = "daily";
        this.runtimeCleanupTime = hourMinuteJoin(recurrence.Daily.hour, recurrence.Daily.minute);
      } else {
        this.runtimeCleanupKind = "daily";
      }
      this.runtimeCleanupNextRunLabel = config.next_run_at ? dateDayMonthHourMinute(config.next_run_at) : "—";
      this.runtimeCleanupLastRunAtRaw = config.last_run_at ?? null;
    },

    /** A lista agrupada por projeto, na ordem do daemon (serviços antes de jobs). */
    get warmTargetGroups() {
      const groups = [];
      for (const target of this.warmTargets?.targets || []) {
        let group = groups[groups.length - 1];
        if (!group || group.projectId !== target.project_id) {
          group = { projectId: target.project_id, projectName: target.project_name, targets: [] };
          groups.push(group);
        }
        group.targets.push(target);
      }
      return groups;
    },

    warmTargetsApply(targets) {
      this.warmTargets = targets;
      this.warmTargetsSaved = Object.fromEntries((targets?.targets || []).map((target) => [target.id, target.warm]));
    },

    async warmTargetsLoad() {
      const warmTargetsResponse = await this.api.rpc("WarmAfterCleanupTargets");
      if (warmTargetsResponse.ok && warmTargetsResponse.value?.WarmAfterCleanupTargets) {
        this.warmTargetsApply(warmTargetsResponse.value.WarmAfterCleanupTargets);
      }
    },

    /** Grava a escolha de um item na hora (o toggle da tela do serviço). */
    async warmTargetChoiceSet(id, warm) {
      const choiceSetResponse = await this.api.rpcChecked({ WarmAfterCleanupChoiceSet: { id, warm } });
      if (choiceSetResponse.ok && choiceSetResponse.value?.WarmAfterCleanupTargets) {
        this.warmTargetsApply(choiceSetResponse.value.WarmAfterCleanupTargets);
        return true;
      }
      this.toastError("erro: " + choiceSetResponse.error);
      await this.warmTargetsLoad();
      return false;
    },

    async runtimeCleanupLoad() {
      await this.warmTargetsLoad();
      const runtimeCleanupConfigGetResponse = await this.api.rpc("RuntimeCleanupConfigGet");
      if (runtimeCleanupConfigGetResponse.ok && runtimeCleanupConfigGetResponse.value?.RuntimeCleanupConfig) {
        this.runtimeCleanupApplyConfig(runtimeCleanupConfigGetResponse.value.RuntimeCleanupConfig.config);
        this.runtimeCleanupLastRunText = runtimeCleanupLastRunSummary(runtimeCleanupConfigGetResponse.value.RuntimeCleanupConfig.last_run);
      }
    },

    runtimeCleanupBuildRecurrence() {
      if (this.runtimeCleanupKind === "interval") {
        return { IntervalHours: Math.max(1, parseInt(this.runtimeCleanupHours, 10) || 1) };
      }
      const [hora, minuto] = hourMinuteSplit(this.runtimeCleanupTime);
      if (this.runtimeCleanupKind === "weekly") {
        return {
          Weekly: {
            weekday: parseInt(this.runtimeCleanupWeekday, 10) || 0,
            hour: hora,
            minute: minuto,
          },
        };
      }
      return {
        Daily: {
          hour: hora,
          minute: minuto,
        },
      };
    },

    async runtimeCleanupSave() {
      this.runtimeCleanupMessage = t("salvando…");
      const runtimeCleanupConfigSetResponse = await this.api.rpcChecked({
        RuntimeCleanupConfigSet: {
          config: {
            enabled: this.runtimeCleanupEnabled,
            recurrence: this.runtimeCleanupBuildRecurrence(),
            containers: this.runtimeCleanupContainers,
            images: this.runtimeCleanupImages,
            images_all: this.runtimeCleanupImagesAll,
            volumes: this.runtimeCleanupVolumes,
            volumes_all: this.runtimeCleanupVolumesAll,
            networks: this.runtimeCleanupNetworks,
            build_cache: this.runtimeCleanupBuildCache,
            build_cache_older_than_hours: retentionHours(this.runtimeCleanupBuildCacheOlderThanHours),
            images_older_than_hours: retentionHours(this.runtimeCleanupImagesOlderThanHours),
            warm_after_cleanup: this.runtimeCleanupWarmAfter,
            last_run_at: this.runtimeCleanupLastRunAtRaw,
          },
        },
      });
      if (runtimeCleanupConfigSetResponse.ok && runtimeCleanupConfigSetResponse.value?.RuntimeCleanupConfig) {
        // As escolhas da lista têm comando próprio: manda só as que mudaram, uma por vez.
        for (const target of this.warmTargets?.targets || []) {
          if (this.warmTargetsSaved[target.id] !== target.warm) {
            if (!(await this.warmTargetChoiceSet(target.id, target.warm))) break;
          }
        }
        await this.warmTargetsLoad();
        this.runtimeCleanupApplyConfig(runtimeCleanupConfigSetResponse.value.RuntimeCleanupConfig.config);
        this.runtimeCleanupLastRunText = runtimeCleanupLastRunSummary(runtimeCleanupConfigSetResponse.value.RuntimeCleanupConfig.last_run);
        this.runtimeCleanupMessage = "";
        this.toastOk(t("configurações salvas"));
      } else {
        this.runtimeCleanupMessage = "";
        this.toastError("erro: " + runtimeCleanupConfigSetResponse.error);
      }
    },

    /** Botão "Executar agora": roda os recursos marcados fora do horário
     * agendado, independente do interruptor geral. Roda em background no
     * daemon — `runtimeCleanupRunning` volta a `false` quando `Event::RuntimeCleanupCompleted`
     * chega (applyBusEvent), não pela resposta deste RPC. */
    async runtimeCleanupRunNow() {
      const anySelected =
        this.runtimeCleanupContainers || this.runtimeCleanupImages || this.runtimeCleanupVolumes || this.runtimeCleanupNetworks || this.runtimeCleanupBuildCache;
      if (!anySelected) {
        this.toastWarn(t("marque pelo menos um recurso"));
        return;
      }
      if (
        !confirm(
          t("Roda a limpeza dos recursos marcados imediatamente, fora do horário agendado. Ação irreversível.")
        )
      ) {
        return;
      }
      this.runtimeCleanupRunning = true;
      this.runtimeCleanupMessage = t("executando…");
      const runtimeCleanupRunNowResponse = await this.api.rpcChecked("RuntimeCleanupRunNow");
      if (!runtimeCleanupRunNowResponse.ok) {
        this.runtimeCleanupRunning = false;
        this.runtimeCleanupMessage = "";
        this.toastError("erro: " + runtimeCleanupRunNowResponse.error);
      }
    },

    async serviceStop() {
      // Mesma confirmação da GUI (handlers/services.luau::service_stop).
      if (!confirm(t("Parar serviço?") + "\n\n" + t("O tráfego para este serviço será interrompido até um novo deploy."))) return;
      const serviceId = this.selectedServiceId;
      const serviceStopResponse = await this.api.rpcChecked({ ServiceStop: { service_id: serviceId } });
      this.toastResult(serviceStopResponse, t("serviço parado"));
      await this.fetchServiceDetail(serviceId);
      await this.refreshNow();
    },

    async serviceReload() {
      const serviceId = this.selectedServiceId;
      const serviceReloadResponse = await this.api.rpcChecked({ ServiceReload: { service_id: serviceId } });
      this.toastResult(serviceReloadResponse, t("serviço recarregado"));
      await this.fetchServiceDetail(serviceId);
    },

    // ── Logs (aba Logs do serviço) ───────────────────────────────────
    // Mesmo endpoint SSE dedicado do client iced (crates/daemon/src/api/
    // http_api.rs::service_logs), com o mesmo histórico inicial via LogsGet
    // (ver startServiceLogs).

    /** LogEntry/LogLine cru → { stream, line, timestamp } com ANSI limpo e
     * truncado (defesa contra uma linha absurda — ex. um dump binário sem
     * quebra — quebrar o layout inteiro da aba, como aconteceu antes de
     * filtrar ANSI: a barra de escape crua virava glifos de caixa e o texto
     * "empilhava" visualmente). Mesmo teto de format/service_detail.luau::
     * log_rows (LINE_MAX). */
    cleanLogEntry(logEntry) {
      const LINE_MAX = 4000;
      let line = stripAnsi(logEntry.line || "");
      if (line.length > LINE_MAX) line = line.slice(0, LINE_MAX) + "…";
      const container = logEntry.container_id ? String(logEntry.container_id).slice(0, 12) : "";
      return { stream: logEntry.stream, line, timestamp: logEntry.timestamp, container };
    },

    /** Entradas do LogsHistory (ordem cronológica) → linhas da tela, com um separador onde o
     * container muda (o histórico atravessa deploys). `previousContainer` = container da linha que
     * vem logo antes (para o encontro com o que já está na tela). */
    historyToLines(entries, previousContainer = "") {
      const lines = [];
      let current = previousContainer;
      for (const entry of entries) {
        const cleaned = this.cleanLogEntry(entry);
        if (cleaned.container && current && cleaned.container !== current) {
          lines.push({ sep: true, stream: "Stdout", line: t("— outro container: ") + cleaned.container + " —", timestamp: cleaned.timestamp, container: "" });
        }
        if (cleaned.container) current = cleaned.container;
        lines.push(cleaned);
      }
      return lines;
    },

    /** Container da primeira linha real da tela (para o separador ao prepor histórico). */
    firstLogContainer() {
      const first = this.serviceLogLines.find((line) => !line.sep && line.container);
      return first ? first.container : "";
    },

    /** "Carregar anteriores": a página de log guardado anterior ao que a tela já mostra. */
    async serviceLogLoadOlder() {
      const serviceId = this.selectedServiceId;
      if (!this.serviceLogMore || !serviceId) return;
      const response = await this.api.rpcChecked({
        LogsHistory: { service_id: serviceId, before: this.serviceLogMore, limit: 500 },
      });
      const history = response.ok ? response.value?.LogsHistory : null;
      if (!history) {
        this.toastError(response.ok ? t("resposta inesperada") : response.error);
        return;
      }
      if (serviceId !== this.selectedServiceId) return;
      // Separador no encontro: o container do fim do trecho novo × o da primeira linha já na tela.
      const older = this.historyToLines(history.entries || []);
      const joinFrom = older.length ? older[older.length - 1].container || "" : "";
      const joinTo = this.firstLogContainer();
      if (joinFrom && joinTo && joinFrom !== joinTo) {
        older.push({ sep: true, stream: "Stdout", line: t("— outro container: ") + joinTo + " —", timestamp: older[older.length - 1].timestamp, container: "" });
      }
      this.serviceLogLines = [...older, ...this.serviceLogLines];
      this.serviceLogMore = history.next_before || null;
    },

    // ── Logs por execução ────────────────────────────────────────────────────

    /** Lê as execuções do serviço: a atual (ou, parado, a mais recente) alimenta o painel ao vivo,
     * as outras viram a lista "Execuções anteriores". Sem log guardado (Compose, desligado), a
     * lista fica vazia e o painel cai no log ao vivo do motor. */
    async serviceLogExecutionsLoad() {
      const serviceId = this.selectedServiceId;
      const response = await this.api.rpc({ LogsExecutions: { service_id: serviceId } });
      if (serviceId !== this.selectedServiceId) return;
      const rows = response.ok ? logExecutionRows(response.value?.LogsExecutions) : [];
      const shown = rows.find((row) => row.current) || rows[0] || null;
      this.serviceLogShown = shown;
      this.serviceLogExecutions = rows.filter((row) => row !== shown);
      // A seleção só vale para o que ainda existe (depois de excluir/limpar).
      const keys = new Set(this.serviceLogExecutions.map((row) => row.key));
      this.serviceLogSelected = this.serviceLogSelected.filter((key) => keys.has(key));
    },

    serviceLogToggle(key) {
      this.serviceLogSelected = this.serviceLogSelected.includes(key)
        ? this.serviceLogSelected.filter((other) => other !== key)
        : [...this.serviceLogSelected, key];
    },

    serviceLogToggleAll() {
      const all = this.serviceLogExecutions.map((row) => row.key);
      this.serviceLogSelected = this.serviceLogSelected.length === all.length ? [] : all;
    },

    serviceLogSelectedBytes() {
      return this.serviceLogExecutions
        .filter((row) => this.serviceLogSelected.includes(row.key))
        .reduce((sum, row) => sum + row.bytes, 0);
    },

    /** Abre a janela de uma execução passada: só as linhas dela, com data e hora, sem ao vivo. */
    async serviceLogExecutionOpen(row) {
      const serviceId = this.selectedServiceId;
      const response = await this.api.rpcChecked({
        LogsHistory: { service_id: serviceId, limit: 500, container_ids: row.containerIds },
      });
      const history = response.ok ? response.value?.LogsHistory : null;
      if (!history) {
        this.toastError(response.ok ? t("resposta inesperada") : response.error);
        return;
      }
      this.serviceLogExecWin = {
        title: `${t("Execução")} ${row.started} → ${row.ended}`,
        containerIds: row.containerIds,
        lines: (history.entries || []).map((entry) => this.cleanLogEntry(entry)),
        more: history.next_before || null,
      };
    },

    /** "Carregar anteriores" dentro da janela de uma execução passada. */
    async serviceLogExecutionLoadOlder() {
      const win = this.serviceLogExecWin;
      const serviceId = this.selectedServiceId;
      if (!win || !win.more || !serviceId) return;
      const response = await this.api.rpcChecked({
        LogsHistory: { service_id: serviceId, before: win.more, limit: 500, container_ids: win.containerIds },
      });
      const history = response.ok ? response.value?.LogsHistory : null;
      if (!history) {
        // Excluída por outro cliente depois de aberta: erro claro, não "vazio".
        this.toastError(response.ok ? t("resposta inesperada") : response.error);
        return;
      }
      if (this.serviceLogExecWin !== win) return;
      win.lines = [...(history.entries || []).map((entry) => this.cleanLogEntry(entry)), ...win.lines];
      win.more = history.next_before || null;
    },

    /** Exclui execuções (irreversível) e recarrega a lista. */
    async serviceLogExecutionsDelete(keys, message) {
      const serviceId = this.selectedServiceId;
      if (!serviceId || keys.length === 0) return;
      if (!confirm(message)) return;
      const response = await this.api.rpcChecked({
        LogsExecutionDelete: { service_id: serviceId, container_ids: keys },
      });
      const done = response.ok ? response.value?.LogsExecutionsDeleted : null;
      if (!done) {
        this.toastError(response.ok ? t("resposta inesperada") : response.error);
        return;
      }
      this.toastOk(t`${done.deleted} execução(ões) excluída(s) · ${formatBytes(done.freed_bytes)} liberados`);
      await this.serviceLogExecutionsLoad();
    },

    serviceLogExecutionDelete(row) {
      return this.serviceLogExecutionsDelete(
        [row.key],
        t`Excluir o log desta execução (${row.started})? Ação irreversível.`
      );
    },

    serviceLogSelectedDelete() {
      const keys = [...this.serviceLogSelected];
      return this.serviceLogExecutionsDelete(
        keys,
        t`Excluir o log de ${keys.length} execução(ões) (${formatBytes(this.serviceLogSelectedBytes())})? Ação irreversível.`
      );
    },

    /** Exposta no store (não só no módulo) porque o modal de logs de job é
     * global — ver bloco "Modais globais de Jobs" em index.html. */
    timeHms,
    dateTimeFull,

    async startServiceLogs() {
      this.stopServiceLogs();
      const serviceId = this.selectedServiceId;
      // Semeia o histórico ANTES de abrir o stream ao vivo — mesma ordem do
      // client iced (handlers/services.luau::open_logs_window): sem isso, um
      // serviço já rodando há tempo (sem stdout novo desde então) mostra a
      // aba vazia para sempre, mesmo tendo logs de sobra.
      // Prefere o log guardado (atravessa deploys e dá "Carregar anteriores"); sem histórico
      // (Compose, serviço sem log gravado, `[logs] enabled = false`), cai no log ao vivo do motor.
      this.serviceLogMore = null;
      this.serviceLogShown = null;
      this.serviceLogExecutions = [];
      this.serviceLogSelected = [];
      this.serviceLogExecWin = null;
      // Só a execução atual (ou a mais recente, com o serviço parado): as outras ficam na lista.
      await this.serviceLogExecutionsLoad();
      if (this.serviceTab !== "logs" || this.selectedServiceId !== serviceId) return;
      const shownIds = this.serviceLogShown ? this.serviceLogShown.containerIds : [];
      const stored = await this.api.rpc({
        LogsHistory: { service_id: serviceId, limit: 500, container_ids: shownIds },
      });
      const history = stored.ok ? stored.value?.LogsHistory : null;
      if (history && (history.entries || []).length > 0) {
        this.serviceLogLines = this.historyToLines(history.entries);
        this.serviceLogMore = history.next_before || null;
      } else {
        const seed = await this.api.rpc({ LogsGet: { service_id: serviceId, tail: 500 } });
        this.serviceLogLines = ((seed.ok && seed.value?.Logs) || []).map(this.cleanLogEntry);
      }
      // A troca de aba pode ter acontecido enquanto o fetch estava em voo —
      // se o usuário já saiu da aba Logs (ou do serviço), não abre a stream.
      if (this.serviceTab !== "logs" || this.selectedServiceId !== serviceId) return;
      this.serviceLogStream = openStream(
        this.api.baseUrl,
        this.api.token,
        `/api/services/${serviceId}/logs`,
        {
          onEvent: (_kind, data) => {
            if (data?.kind === "bus_batch" && Array.isArray(data.events)) {
              for (const event of data.events) {
                const line = event?.LogLine;
                if (line) this.serviceLogLines.push(this.cleanLogEntry(line));
              }
              const MAX = 2000;
              if (this.serviceLogLines.length > MAX) {
                this.serviceLogLines.splice(0, this.serviceLogLines.length - MAX);
              }
            }
          },
        }
      );
    },

    stopServiceLogs() {
      this.serviceLogStream?.close();
      this.serviceLogStream = null;
    },

    setServiceTab(tab) {
      this.serviceTab = tab;
      if (tab === "logs") this.startServiceLogs();
      else this.stopServiceLogs();
    },
  });
});

// Dispara `alpine:init` só agora — todos os listeners acima (login.js,
// dashboard.js, o Alpine.store deste arquivo) já estão registrados.
Alpine.start();

if ("serviceWorker" in navigator) {
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("/sw.js").catch(() => {
      /* PWA opcional — a app funciona normalmente sem o SW */
    });
  });
}
