import { t } from "./i18n.js";
// format.js — timestamps, durações e paleta de estado. Porta de
// crates/rustploy-gui/views/scripts/format/time.luau e format/util.luau (só as
// partes usadas pelo dashboard nesta fase).

/** epoch (ms) de um RFC3339 ("...Z" ou offset). */
function toEpochMs(isoTimestamp) {
  if (typeof isoTimestamp !== "string") return null;
  const epochMs = Date.parse(isoTimestamp);
  return Number.isNaN(epochMs) ? null : epochMs;
}

/** "HH:MM:SS" local. */
export function timeHms(isoTimestamp) {
  const epochMs = toEpochMs(isoTimestamp);
  if (epochMs === null) return "";
  const date = new Date(epochMs);
  const padTwoDigits = (value) => String(value).padStart(2, "0");
  return `${padTwoDigits(date.getHours())}:${padTwoDigits(date.getMinutes())}:${padTwoDigits(date.getSeconds())}`;
}

/** "dd/mm HH:MM:SS" local. */
export function dateDayMonthHourMinuteSecond(isoTimestamp) {
  const epochMs = toEpochMs(isoTimestamp);
  if (epochMs === null) return "";
  const date = new Date(epochMs);
  const padTwoDigits = (value) => String(value).padStart(2, "0");
  return `${padTwoDigits(date.getDate())}/${padTwoDigits(date.getMonth() + 1)} ${padTwoDigits(date.getHours())}:${padTwoDigits(date.getMinutes())}:${padTwoDigits(date.getSeconds())}`;
}

/** "dd/mm/aaaa HH:MM:SS" local (log de uma execução antiga: a data importa). */
export function dateTimeFull(isoTimestamp) {
  const epochMs = toEpochMs(isoTimestamp);
  if (epochMs === null) return "";
  const date = new Date(epochMs);
  const padTwoDigits = (value) => String(value).padStart(2, "0");
  return `${padTwoDigits(date.getDate())}/${padTwoDigits(date.getMonth() + 1)}/${date.getFullYear()} ${padTwoDigits(date.getHours())}:${padTwoDigits(date.getMinutes())}:${padTwoDigits(date.getSeconds())}`;
}

/** Linhas da lista "Execuções anteriores" (LogsExecutions): rótulos prontos para a tela. */
export function logExecutionRows(executions) {
  return (executions || []).map((execution) => {
    const outcome = execution.outcome || "";
    let outcomeLabel = t("sem deploy associado");
    let outcomeKind = "muted";
    if (outcome === "Failed" || outcome === "RollingBack") {
      outcomeLabel = t("Falhou");
      outcomeKind = "bad";
    } else if (outcome === "Stopped" || outcome === "Pruning") {
      outcomeLabel = t("Substituída");
    } else if (outcome === "Live") {
      outcomeLabel = t("Ativa");
      outcomeKind = "ok";
    } else if (outcome) {
      outcomeLabel = outcome;
    }
    return {
      key: (execution.container_ids || [])[0] || "",
      containerIds: execution.container_ids || [],
      deploymentId: execution.deployment_id || "",
      image: execution.image || "",
      started: dateTimeFull(execution.started_at),
      ended: dateTimeFull(execution.ended_at),
      lines: execution.lines || 0,
      size: formatBytes(execution.bytes || 0),
      bytes: execution.bytes || 0,
      current: !!execution.current,
      partial: !!execution.partial,
      outcomeLabel,
      outcomeKind,
    };
  });
}

/** "dd/mm HH:MM" local (sem segundos — usado em listas Docker/Registry). */
export function dateDayMonthHourMinute(isoTimestamp) {
  const epochMs = toEpochMs(isoTimestamp);
  if (epochMs === null) return "";
  const date = new Date(epochMs);
  const padTwoDigits = (value) => String(value).padStart(2, "0");
  return `${padTwoDigits(date.getDate())}/${padTwoDigits(date.getMonth() + 1)} ${padTwoDigits(date.getHours())}:${padTwoDigits(date.getMinutes())}`;
}

/** `term` já em minúsculas; casa se algum campo (string) contém `term`
 * (substring, case-insensitive). Porta de format/util.luau::matches. */
function matchesTerm(term, fields) {
  if (!term) return true;
  return fields.some((field) => typeof field === "string" && field.toLowerCase().includes(term));
}

/* ── Ponte entre o <input type="time"> e o protocolo ────────────────────────
 * Porta de format/time.luau::hm_join/hm_split. O input nativo guarda o horário
 * numa string única "HH:MM"; o daemon sempre falou em `{hour, minute}`
 * separados (Recurrence::Daily/Weekly, RuntimeCleanupConfig). A tradução mora
 * aqui para que o contrato HTTP não mude por causa de uma troca de widget. */

/** (hour, minute) -> "HH:MM", saturando na faixa válida. */
export function hourMinuteJoin(hour, minute) {
  let hourValue = Math.floor(Number(hour) || 0);
  let minuteValue = Math.floor(Number(minute) || 0);
  if (hourValue < 0) hourValue = 0; else if (hourValue > 23) hourValue = 23;
  if (minuteValue < 0) minuteValue = 0; else if (minuteValue > 59) minuteValue = 59;
  return `${String(hourValue).padStart(2, "0")}:${String(minuteValue).padStart(2, "0")}`;
}

/** "HH:MM" -> [hour, minute]. Vazio ou malformado vira 0h00, o mesmo default
 * que o `Number(...) || 0` dos handlers já usava. */
export function hourMinuteSplit(hourMinuteText) {
  const match = /^(\d{1,2}):(\d{1,2})$/.exec(String(hourMinuteText ?? ""));
  if (!match) return [0, 0];
  let hour = Math.floor(Number(match[1]));
  let minute = Math.floor(Number(match[2]));
  if (hour < 0 || hour > 23) hour = 0;
  if (minute < 0 || minute > 59) minute = 0;
  return [hour, minute];
}

/** Ns ou Mm Ns. */
export function formatSeconds(secs) {
  const totalSeconds = Math.floor(Number(secs) || 0);
  const minutes = Math.floor(totalSeconds / 60);
  const remainingSeconds = totalSeconds % 60;
  return minutes > 0 ? `${minutes}m ${remainingSeconds}s` : `${remainingSeconds}s`;
}

/** dd hh mm / hh mm / mm ss, o maior campo não-zero primeiro. */
export function formatUptime(secs) {
  const totalSeconds = Math.floor(Number(secs) || 0);
  const days = Math.floor(totalSeconds / 86400);
  const hours = Math.floor((totalSeconds % 86400) / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const remainingSeconds = totalSeconds % 60;
  if (days > 0) return `${days}d ${hours}h ${minutes}m`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  return `${minutes}m ${remainingSeconds}s`;
}

/** Duração de um deployment (finished_at ou agora) − started_at. */
export function formatDuration(deployment) {
  const start = toEpochMs(deployment.started_at);
  if (start === null) return "0s";
  const finish = deployment.finished_at ? toEpochMs(deployment.finished_at) : Date.now();
  const secs = Math.max(0, Math.floor(((finish ?? Date.now()) - start) / 1000));
  return formatSeconds(secs);
}

/** DeployState → (rótulo, kind semântico p/ .state_<kind>). Todo estado
 * terminal tem rótulo próprio: `Pruning` (deploy que ficou no ar e foi
 * substituído por um mais novo) caía no "BUILDING" azul e pulsante. Os rótulos
 * passam pelo `t()` como os da GUI (que em pt-BR diz "NO AR", não "LIVE").
 * Par de format/util.luau::state_label_color/state_kind. */
export function stateLabelKind(state) {
  if (state === "Live") return [t("NO AR"), "ok"];
  if (state === "Stopped") return [t("PARADO"), "muted"];
  if (state === "Pruning") return [t("SUBSTITUÍDO"), "muted"];
  if (state === "Failed") return [t("FALHOU"), "bad"];
  if (state === "RollingBack") return [t("REVERTENDO"), "warn"];
  if (state === "PreDeployCheck") return [t("PRÉ-DEPLOY CHECK"), "info"];
  return [t("CONSTRUINDO"), "info"];
}

/** Estados em que o deployment não anda mais (domain::DeployState::is_terminal). */
export function deployStateTerminal(state) {
  return state === "Live" || state === "Stopped" || state === "Failed" || state === "Pruning";
}

/** ServiceStatus (string ou `{Error: "..."}`) → (rótulo, kind). Porta de
 * format/util.luau::status_label_color/status_kind. */
export function serviceStatusLabelKind(status) {
  if (typeof status === "object" && status?.Error !== undefined) return ["Error", "bad"];
  switch (status) {
    case "Running":
      return ["Running", "ok"];
    case "Deploying":
      return ["Deploying", "info"];
    case "Queued":
      return [t("Na fila"), "muted"];
    case "Degraded":
      return ["Degraded", "warn"];
    case "Stopping":
    case "Stopped":
      return ["Stopped", "muted"];
    default:
      return ["Error", "bad"];
  }
}

/** Tamanho de bytes legível ("—" para 0/ausente). */
// Motivo de falha vindo do daemon (`DeployStateChanged.message`,
// `ServiceStatus::Error(...)`) reduzido ao que cabe numa linha de status:
// primeira linha não-vazia, aparada e truncada. O texto original costuma ser
// multi-linha (a saída de erro do `docker build`) — o log completo continua na
// aba de logs. Devolve "" quando não há motivo, para o chamador cair no texto
// genérico. Espelha `format/util.luau::short_reason` na GUI iced.
export function shortReason(message, max = 140) {
  if (typeof message !== "string") return "";
  for (const linha of message.split(/\r?\n/)) {
    const limpa = linha.trim();
    if (limpa) return limpa.length > max ? limpa.slice(0, max - 1) + "…" : limpa;
  }
  return "";
}

export function formatBytes(bytes) {
  const byteCount = Number(bytes) || 0;
  if (byteCount === 0) return "—";
  const KB = 1024,
    MB = KB * 1024,
    GB = MB * 1024;
  if (byteCount >= GB) return (byteCount / GB).toFixed(1) + " GB";
  if (byteCount >= MB) return (byteCount / MB).toFixed(0) + " MB";
  return (byteCount / KB).toFixed(0) + " KB";
}

/** Resumo curto da origem de um serviço (ServiceSource externally-tagged). */
export function sourceSummary(source) {
  if (!source || typeof source !== "object") return "—";
  if (source.Registry) return source.Registry.image || "—";
  if (source.Git) return `${source.Git.url} @ ${source.Git.branch}`;
  if (source.Archive) return source.Archive.original_filename || source.Archive.archive_id || t("zip enviado");
  if (source.Compose) return "docker-compose";
  return "—";
}

/** Heurística "isso parece uma URL de Git, não uma imagem de registry".
 * Porta de helpers.luau::looks_like_git_url. */
export function looksLikeGitUrl(url) {
  const trimmed = (url || "").trim();
  return (
    trimmed.startsWith("https://") ||
    trimmed.startsWith("http://") ||
    trimmed.startsWith("git@") ||
    trimmed.startsWith("ssh://") ||
    trimmed.startsWith("file://") ||
    trimmed.endsWith(".git")
  );
}

/** `<secret:NOME>` ou `secret:NOME` → "NOME" (ou null se não for referência).
 * Porta de helpers.luau::parse_secret_ref. */
export function parseSecretRef(text) {
  const trimmed = (text || "").trim();
  const match = trimmed.match(/^<secret:(.+)>$/) || trimmed.match(/^secret:(.+)$/);
  if (!match) return null;
  const name = match[1].trim();
  return name || null;
}

/** O valor de uma env como o `EnvValueSet` espera, a partir do texto digitado na edição no lugar:
 * `<secret:NOME>`/`secret:NOME` (ou qualquer texto, se a variável JÁ era um secret: aí o texto é o
 * nome do secret) vira `{Secret}`; o resto é `{Plain}`. */
export function envValueFromDraft(draft, wasSecret) {
  const ref = parseSecretRef(draft);
  if (ref) return { Secret: ref };
  if (wasSecret) return { Secret: (draft || "").trim() };
  return { Plain: draft };
}

/** env_vars + env_comments → texto `.env` (KEY=VALUE, secrets como
 * `<secret:NOME>`, comentários `# ...` na posição ancorada por `before_key`).
 * Porta literal de format/service_detail.luau::env_dotenv_with_comments. */
export function dotenvFromVars(vars, comments) {
  const activeVars = vars || [];
  const activeComments = comments || [];
  const lines = [];
  for (const activeVar of activeVars) {
    for (const activeComment of activeComments) {
      if (activeComment.before_key === activeVar.key) lines.push(activeComment.text);
    }
    const displayValue = activeVar.value?.Secret !== undefined ? `<secret:${activeVar.value.Secret}>` : activeVar.value?.Plain || "";
    lines.push(`${activeVar.key}=${displayValue}`);
  }
  for (const activeComment of activeComments) {
    if (activeComment.before_key === null || activeComment.before_key === undefined) lines.push(activeComment.text);
  }
  return lines.join("\n");
}

/** env_vars + env_comments → linhas pra exibição na lista normal (fora do
 * editor `.env` bruto), comentários `# ...` intercalados na posição ancorada
 * por `before_key`. Cada linha de comentário ganha uma `key` sintética
 * (`__cN`) pra servir de `:key` do `x-for` — comentários não têm chave
 * própria. Porta de format/service_detail.luau::env_json_with_comments. */
export function envRowsWithComments(vars, comments) {
  const activeVars = vars || [];
  const activeComments = comments || [];
  const rows = [];
  for (const activeVar of activeVars) {
    activeComments.forEach((activeComment, commentIndex) => {
      if (activeComment.before_key === activeVar.key) rows.push({ key: `__c${commentIndex}`, isComment: true, text: activeComment.text });
    });
    rows.push({
      key: activeVar.key,
      isComment: false,
      value: activeVar.value?.Plain ?? (activeVar.value?.Secret ? `<secret:${activeVar.value.Secret}>` : ""),
      isSecret: !!activeVar.value?.Secret,
      // Nome do secret que a variável referencia ("" se for em claro): o botão 🔓 usa.
      secretName: activeVar.value?.Secret || "",
    });
  }
  activeComments.forEach((activeComment, commentIndex) => {
    if (activeComment.before_key === null || activeComment.before_key === undefined) {
      rows.push({ key: `__c${commentIndex}`, isComment: true, text: activeComment.text });
    }
  });
  return rows;
}

/** Remove sequências de escape ANSI (cor/cursor/erase) de uma linha de log.
 * Porta literal de format/util.luau::strip_ansi. Sem isso, um logger colorido
 * (chalk/pino-pretty/etc.) manda bytes de controle que o HTML não interpreta
 * — em vez de cor, viram glifos de caixa (░/□) e o texto quebra visualmente
 * (linhas empilhando por cima umas das outras). */
export function stripAnsi(text) {
  let cleanedText = text || "";
  // CSI: ESC [ params byte-final(letra) — cobre SGR (cor), erase (K/J), cursor.
  cleanedText = cleanedText.replace(/\x1b\[[\d;?]*[a-zA-Z]/g, "");
  // OSC: ESC ] … BEL.
  cleanedText = cleanedText.replace(/\x1b\][^\x07]*\x07/g, "");
  // Qualquer ESC + 1 byte remanescente (ESC c, ESC =, …).
  cleanedText = cleanedText.replace(/\x1b./g, "");
  // CR/NUL soltos.
  cleanedText = cleanedText.replace(/[\r\0]/g, "");
  return cleanedText;
}

/** Nome aceito: começa com letra ou `_`; o resto são letras, dígitos, `_`, `.`
 * e `-`. Espelha platform/env_validation.rs no daemon, que é quem garante de
 * fato; aqui é só para avisar antes de enviar. */
export function validEnvKey(key) {
  return /^[A-Za-z_][A-Za-z0-9_.-]*$/.test(key || "");
}

/** Texto de um toast com as 3 primeiras de `errors` e "+N". */
export function dotenvErrorsMessage(errors) {
  const shown = errors.slice(0, 3).join("\n");
  return errors.length > 3 ? t`${shown}\n… e mais ${errors.length - 3}` : shown;
}

/** Valida a chave nova do campo "adicionar": nome inválido avisa e aborta;
 * chave que já existe pede confirmação (gravar substitui o valor e manda a
 * var para o fim). `true` = pode seguir. */
export function confirmEnvKey(store, key, existingVars) {
  if (!validEnvKey(key)) {
    store.toastError(t`Nome inválido: "${key}" — use letras, dígitos e _, sem começar por dígito`);
    return false;
  }
  if ((existingVars || []).some((envVar) => envVar.key === key)) {
    return confirm(t`${key} já existe; o valor atual será substituído. Sobrescrever?`);
  }
  return true;
}

/** Parseia um blob .env em `{vars, comments, errors}`. `errors` lista, com o
 * número da linha, o que NÃO pôde ser lido (linha sem `=`, nome inválido,
 * chave repetida); quem chama não grava com erro, senão a variável sumiria
 * calada. Porta literal de helpers.luau::parse_dotenv. */
export function parseDotenv(text) {
  const vars = [];
  const comments = [];
  const errors = [];
  const firstLineOf = new Map();
  let pending = [];
  (text || "").split("\n").forEach((rawLine, index) => {
    const lineNumber = index + 1;
    const trimmedLine = rawLine.trim();
    if (trimmedLine === "") return;
    if (trimmedLine.startsWith("#")) {
      pending.push(trimmedLine);
      return;
    }
    const equalsIndex = trimmedLine.indexOf("=");
    if (equalsIndex < 0) {
      errors.push(t`linha ${lineNumber}: falta o '=' (${trimmedLine})`);
      return;
    }
    const key = trimmedLine.slice(0, equalsIndex).trim();
    if (!key) {
      errors.push(t`linha ${lineNumber}: falta o nome antes do '='`);
      return;
    }
    if (!validEnvKey(key)) {
      errors.push(t`linha ${lineNumber}: nome inválido "${key}"`);
      return;
    }
    if (firstLineOf.has(key)) {
      errors.push(t`linha ${lineNumber}: ${key} repetida (já definida na linha ${firstLineOf.get(key)})`);
      return;
    }
    firstLineOf.set(key, lineNumber);
    const rawValue = trimmedLine.slice(equalsIndex + 1).trim();
    for (const commentText of pending) comments.push({ text: commentText, before_key: key });
    pending = [];
    const secret = parseSecretRef(rawValue);
    vars.push({ key, value: secret ? { Secret: secret } : { Plain: rawValue } });
  });
  for (const commentText of pending) comments.push({ text: commentText, before_key: null });
  return { vars, comments, errors };
}

// ── Connection tab: URLs de conexão por tipo de serviço/banco ────────────
// Porta de format/service_detail.luau (safe_name/internal_url/external_url +
// os helpers internos de credenciais/esquema/percent-encode).

/** Normaliza um nome de serviço para `[a-z0-9_]`, mesmo algoritmo de
 * `crate::normalize_name` (Rust) / `format/service_detail.luau::safe_name`. */
export function safeName(name) {
  let out = "";
  let lastDash = true;
  for (const character of name || "") {
    if (/[a-zA-Z0-9]/.test(character)) {
      out += character.toLowerCase();
      lastDash = false;
    } else if (!lastDash) {
      out += "_";
      lastDash = true;
    }
  }
  return out.replace(/^_+/, "").replace(/_+$/, "");
}

function internalScheme(databaseKind) {
  const normalizedKind = (databaseKind || "").toLowerCase();
  if (normalizedKind === "postgres" || normalizedKind === "postgresql") return "postgresql";
  if (normalizedKind === "mysql" || normalizedKind === "mariadb") return "mysql";
  if (normalizedKind === "redis") return "redis";
  if (normalizedKind === "mongodb" || normalizedKind === "mongo") return "mongodb";
  if (normalizedKind === "rabbitmq") return "amqp";
  if (normalizedKind === "nats") return "nats";
  return null; // kafka / serviço comum: passthrough sem esquema
}

/** Chave do serviço que recebe o tráfego dentro de um compose: `ingress_service`
 * se declarado, senão a primeira chave de `services:`. É o hostname que resolve
 * na rede do projeto e **não muda** quando o serviço do rustploy é renomeado
 * (o YAML continua o mesmo). Espelha `compose_host` de format/service_detail.luau. */
export function composeHost(content, ingressService) {
  if (ingressService) return ingressService;
  let inServices = false;
  for (const line of String(content || "").split("\n")) {
    if (!inServices) {
      if (/^services:\s*$/.test(line)) inServices = true;
      continue;
    }
    const match = line.match(/^\s+([\w.-]+):/);
    if (match) return match[1];
    // linha em branco ou comentário: segue; outra coisa sem recuo encerra o bloco.
    if (!/^\s*$/.test(line) && !/^\s*#/.test(line)) return null;
  }
  return null;
}

/** URL de conexão dentro da rede Docker do daemon (`rp_<safe>:<porta>`, com
 * esquema por tipo de banco). */
export function internalUrl(databaseKind, safe, port, composeHostName) {
  const host = `${composeHostName || `rp_${safe}`}:${port}`;
  const scheme = internalScheme(databaseKind);
  return scheme ? `${scheme}://${host}` : host;
}

function envPlain(vars, key) {
  const variable = (vars || []).find((variable) => variable.key === key);
  return variable?.value?.Plain || null;
}

/** (database, user, password) lidos das env vars conhecidas do banco. */
function databaseCredentials(databaseKind, vars) {
  const normalizedKind = (databaseKind || "").toLowerCase();
  if (normalizedKind === "postgres" || normalizedKind === "postgresql") {
    return [envPlain(vars, "POSTGRES_DB"), envPlain(vars, "POSTGRES_USER"), envPlain(vars, "POSTGRES_PASSWORD")];
  }
  if (normalizedKind === "mysql" || normalizedKind === "mariadb") {
    return [envPlain(vars, "MYSQL_DATABASE"), envPlain(vars, "MYSQL_USER"), envPlain(vars, "MYSQL_PASSWORD")];
  }
  if (normalizedKind === "mongodb" || normalizedKind === "mongo") {
    return [null, envPlain(vars, "MONGO_INITDB_ROOT_USERNAME"), envPlain(vars, "MONGO_INITDB_ROOT_PASSWORD")];
  }
  if (normalizedKind === "redis") return [null, null, envPlain(vars, "REDIS_PASSWORD")];
  if (normalizedKind === "rabbitmq") return [null, envPlain(vars, "RABBITMQ_DEFAULT_USER"), envPlain(vars, "RABBITMQ_DEFAULT_PASS")];
  return [null, null, null];
}

function withDatabaseCredentials(base, database, user, password) {
  let url = base;
  if (database) url += `/${database}`;
  const params = [];
  if (user) params.push(`user=${user}`);
  if (password) params.push(`password=${password}`);
  if (params.length) url += `?${params.join("&")}`;
  return url;
}

function percentEncode(text) {
  return encodeURIComponent(text).replace(/[!'()*]/g, (character) => "%" + character.charCodeAt(0).toString(16).toUpperCase());
}

function userinfo(user, password) {
  const encodedUser = user ? percentEncode(user) : "";
  const encodedPassword = password ? percentEncode(password) : "";
  if (!encodedUser && !encodedPassword) return "";
  return encodedPassword ? `${encodedUser}:${encodedPassword}@` : `${encodedUser}@`;
}

function externalScheme(databaseKind) {
  if (databaseKind === "mysql") return "mysql";
  if (databaseKind === "mariadb") return "mariadb";
  if (databaseKind === "redis") return "redis";
  if (databaseKind === "mongodb" || databaseKind === "mongo") return "mongodb";
  if (databaseKind === "rabbitmq") return "amqp";
  if (databaseKind === "nats") return "nats";
  return null;
}

function databaseConnectionUrl(databaseKind, host, port, database, user, password) {
  const normalizedKind = (databaseKind || "").toLowerCase();
  const hostAndPort = `${host}:${port}`;
  if (normalizedKind === "postgres" || normalizedKind === "postgresql") {
    return "jdbc:" + withDatabaseCredentials(`postgresql://${hostAndPort}`, database, user, password);
  }
  const scheme = externalScheme(normalizedKind);
  if (!scheme) return hostAndPort;
  let url = `${scheme}://${userinfo(user, password)}${hostAndPort}`;
  if (database) url += `/${database}`;
  else if (normalizedKind === "mongodb" || normalizedKind === "mongo") url += "/";
  if ((normalizedKind === "mongodb" || normalizedKind === "mongo") && user) url += "?authSource=admin";
  return url;
}

function urlHost(apiUrl) {
  const normalizedUrl = (apiUrl || "").replace(/\s/g, "");
  if (!normalizedUrl) return null;
  const match = normalizedUrl.match(/^[a-zA-Z][\w+.-]*:\/\/([^:/]+)/);
  return match ? match[1] : normalizedUrl.match(/^([^:/]+)/)?.[1] || null;
}

/** URL de conexão externa: domínio HTTP tem prioridade; sem domínio, cai
 * pro passthrough TCP (host_port) com a URL idiomática do banco. */
export function externalUrl(domain, tls, hostPort, databaseKind, apiUrl, envVars) {
  const [database, user, password] = databaseCredentials(databaseKind, envVars);
  if (domain && domain.trim()) {
    const clean = domain.replace(/\/+$/, "");
    return `${tls ? "https" : "http"}://${clean}`;
  }
  if (hostPort) {
    const host = urlHost(apiUrl) || "<host>";
    return databaseConnectionUrl(databaseKind, host, String(hostPort), database, user, password);
  }
  return "—";
}

// ── Deploy Engine / Monitoring / Ingress ──────────────────────────────────
// Porta de format/dashboard.luau (ingress/host_ports/monitoring/eng_*) e
// format/util.luau::domain_routes/pair_list — mesmas fórmulas, sem a truncagem
// por coluna (Util.ellipsis/col_budgets), que só existe no glacier por causa
// da janela redimensionável; aqui o CSS já cuida do overflow.

/** `msg.services` (`[{project_name, service}]`) → `[{svc, proj}]`. */
export function servicePairList(services) {
  return (services || []).map((service) => ({ svc: service.service, proj: service.project_name || "" }));
}

/** `spec.domains` se houver, senão o legado `domain`/`tls_enabled`. Porta
 * literal de format/util.luau::domain_routes — ver memória multi_domain_routes:
 * é o helper canônico, não reimplementar ad-hoc. */
export function domainRoutes(spec) {
  if (spec.domains && spec.domains.length > 0) {
    return spec.domains.map((domain) => ({ domain: domain.domain, port: domain.port ?? null, tls: domain.tls === true }));
  }
  if (spec.domain && spec.domain.trim()) {
    return [{ domain: spec.domain, port: null, tls: spec.tls_enabled === true }];
  }
  return [];
}

/** Ingress: uma linha por rota de domínio (não filtrado pela busca). */
export function ingressRows(pairs) {
  const rows = [];
  for (const pair of pairs) {
    const spec = pair.svc.spec;
    for (const route of domainRoutes(spec)) {
      if (route.domain && route.domain.trim()) {
        const cport = route.port ?? spec.port;
        rows.push({
          domain: route.domain,
          url: `${route.tls ? "https" : "http"}://${route.domain}`,
          service: spec.name,
          serviceId: pair.svc.id,
          project: pair.proj,
          upstream: `:${cport}`,
          tls: route.tls ? "TLS" : "—",
        });
      }
    }
  }
  return rows;
}

/** Portas TCP efetivas de um spec: a lista `tcp_ports`, ou o `host_port` legado (uma porta para a
 * `port` do serviço). Mesmo idioma de `ServiceSpec::tcp_routes` no lado Rust. */
export function tcpRoutes(spec) {
  if (spec.tcp_ports && spec.tcp_ports.length) return spec.tcp_ports;
  if (spec.host_port != null) return [{ host_port: spec.host_port }];
  return [];
}

/** Portas TCP de host: uma linha por porta TCP de cada serviço. `host` (o nome por onde a webui
 * foi aberta, `location.hostname`) dá a URL https das portas com HTTPS; vazio = sem URL. */
export function hostPortRows(pairs, host = "") {
  const rows = [];
  for (const pair of pairs) {
    const spec = pair.svc.spec;
    for (const route of tcpRoutes(spec)) {
      const containerPort = route.container_port ?? spec.port;
      // https://<host>:<porta> só com HTTPS (docs/plano-porta-tcp-com-https.md); repasse puro não tem URL.
      const url = route.tls === true && host && route.host_port ? `https://${host}:${route.host_port}` : "";
      rows.push({
        service: spec.name,
        serviceId: pair.svc.id,
        project: pair.proj,
        projectId: spec.project_id,
        hostPort: route.host_port,
        containerPort: route.label ? `${containerPort} (${route.label})` : containerPort,
        // HTTPS feito pelo daemon na entrada (TcpPortRoute.tls); ausente = repasse puro.
        tls: route.tls === true ? "HTTPS" : "—",
        url,
        // O que a coluna TLS mostra: a URL, ou "HTTPS"/"—" (uma coluna só, duas não cabem).
        tlsUrl: url || (route.tls === true ? "HTTPS" : "—"),
      });
    }
  }
  rows.sort((left, right) => left.hostPort - right.hostPort);
  return rows;
}

/** Monitoring: uma linha por serviço COM métricas vivas (`metricsById[id]`
 * só existe depois do primeiro evento `ContainerMetrics`). */
export function monitoringRows(pairs, metricsById) {
  const rows = [];
  for (const pair of pairs) {
    const metricsPoint = metricsById && metricsById[pair.svc.id];
    if (metricsPoint) {
      rows.push({
        name: pair.svc.spec.name,
        serviceId: pair.svc.id,
        project: pair.proj,
        projectId: pair.svc.spec.project_id,
        cpu: `${(metricsPoint.cpu_percent || 0).toFixed(1)}%`,
        mem: formatBytes(metricsPoint.mem_used_bytes),
        rx: formatBytes(metricsPoint.net_rx_bytes),
        tx: formatBytes(metricsPoint.net_tx_bytes),
      });
    }
  }
  return rows;
}

/** Passos do stepper do deploy. "Obter" agrupa pull/clone/build/compose para
 * a linha não depender do tipo de serviço (imagem, git ou compose). Espelha
 * format/dashboard.luau::DEPLOY_STEPS. */
const DEPLOY_STEPS = [
  { label: "Fila", states: ["Pending"] },
  { label: "Checks", states: ["PreDeployCheck"] },
  { label: "Deps", states: ["ResolvingDeps"] },
  { label: "Obter", states: ["PullingImage", "CloningRepo", "BuildingImage", "ComposingUp"] },
  { label: "Staging", states: ["Staging"] },
  { label: "Health", states: ["HealthcheckPolling"] },
  { label: "Swap", states: ["SwappingIn", "Draining", "Promoting"] },
  { label: "Live", states: ["Live"] },
];

function deployStepIndex(state) {
  return DEPLOY_STEPS.findIndex((step) => step.states.includes(state));
}

/** Linha de passos: [{label, status}] com status done|current|failed|pending.
 * Na falha o passo marcado é o de onde a última transição saiu (`from` do
 * `→ Failed`); sem histórico, nenhum passo é marcado como falho. */
export function deployStepper(info) {
  const state = info.state;
  let currentStep = deployStepIndex(state);
  let failed = -1;
  if (state === "Live" || state === "Stopped" || state === "Pruning") {
    currentStep = DEPLOY_STEPS.length;
  } else if (state === "Failed" || state === "RollingBack") {
    const log = info.states || [];
    for (let index = log.length - 1; index >= 0; index--) {
      const stepIndex = deployStepIndex(log[index].from);
      if (stepIndex >= 0) {
        failed = stepIndex;
        break;
      }
    }
    currentStep = failed;
  }
  return DEPLOY_STEPS.map((step, index) => ({
    label: t(step.label),
    status: index === failed ? "failed" : index < currentStep ? "done" : index === currentStep ? "current" : "pending",
  }));
}

/** Detalhe do deploy para o modal: uma linha por transição (estado em que
 * entrou, quanto durou, mensagem). A duração do estado é até a transição
 * seguinte; o último fica com o tempo de fase corrente / total. */
export function deployDetailRows(info) {
  const log = info.states || [];
  return log.map((transition, index) => {
    const start = Date.parse(transition.at);
    const end = index + 1 < log.length ? Date.parse(log[index + 1].at) : null;
    const secs = end !== null ? Math.max(0, Math.round((end - start) / 1000)) : info.current_state_secs;
    const last = index === log.length - 1;
    return {
      state: transition.to,
      label: transition.to,
      kind: transition.to === "Failed" ? "bad" : last && info.state === transition.to ? "info" : "ok",
      dur: last && deployStateTerminal(transition.to) ? "—" : formatSeconds(secs),
      msg: transition.message || "",
    };
  });
}

/** Deploy Engine: "Executando agora". */
/** A fila tem deploys, execuções de job e aquecimentos de job; os dois últimos levam um selo antes do nome. */
function itemLabel(info) {
  if (info.kind === "Job") return `[${t`job`}] ${info.service_name}`;
  if (info.kind === "Warm") return `[${t`aquecimento`}] ${info.service_name}`;
  return info.service_name;
}

export function deployEngineActiveRows(active) {
  return (active || []).map((info) => {
    const isDeploy = !info.kind || info.kind === "Deploy";
    // Job e aquecimento não passam pelas etapas do deploy: "Executando", sem a faixa.
    const [label, kind] = isDeploy ? stateLabelKind(info.state) : [t("EXECUTANDO"), "info"];
    return {
      service: itemLabel(info),
      isWarm: info.kind === "Warm",
      isDeploy,
      project: info.project_name,
      stateLabel: label,
      stateKind: kind,
      steps: isDeploy ? deployStepper(info) : [],
      detail: deployDetailRows(info),
      total: formatSeconds(info.elapsed_secs),
      phase: formatSeconds(info.current_state_secs),
      serviceId: info.service_id,
      deploymentId: info.deployment_id,
    };
  });
}

/** Deploy Engine: "Na fila" (o primeiro é o próximo a rodar). */
export function deployEngineQueuedRows(queued) {
  return (queued || []).map((info, index) => ({
    deploymentId: info.deployment_id,
    pos: index + 1,
    serviceId: info.service_id,
    service: itemLabel(info),
      isWarm: info.kind === "Warm",
    project: info.project_name,
  }));
}

// ── Docker (host-wide: containers/imagens/volumes/networks) ──────────────
// Porta de format/dashboard.luau::runtime_containers/runtime_images/runtime_volumes/
// runtime_networks — mesmas fórmulas, sem a truncagem por coluna (decisão já
// tomada na Fase 5: o CSS cuida do overflow na web).

/** Containers do host (rodando + parados). `canRemove` só nos parados (o
 * Docker recusa `rm` de um rodando sem force). `owner` mostra projeto/serviço
 * quando atribuído, senão "rustploy" (managed) ou "—". Um container cujo serviço
 * sumiu do estado por um commit externo ("removido no git") é um **órfão**: `owner`
 * diz isso, e `canStop` oferece parar (depois, Remover) enquanto ele ainda roda. */
export function runtimeContainerRows(list, term) {
  const searchTerm = (term || "").toLowerCase();
  const sorted = [...(list || [])].sort((left, right) => (left.name || "").localeCompare(right.name || ""));
  const rows = [];
  for (const container of sorted) {
    if (!matchesTerm(searchTerm, [container.name, container.image, container.state, container.project || "", container.service || "", container.removed_in_git || ""])) continue;
    const stateLabel = containerStateLabel(container.state);
    const removedInGit = container.removed_in_git || "";
    let owner;
    if (removedInGit) owner = t`removido no git (${removedInGit})`;
    else if (container.project && container.service) owner = `${container.project} / ${container.service}`;
    else if (container.managed) owner = "rustploy";
    else owner = "—";
    const image = (container.image || "—").replace(/^sha256:/, "");
    rows.push({
      idFull: container.id || "",
      id: (container.id || "").slice(0, 12),
      name: container.name || "—",
      image,
      owner,
      stateLabel: stateLabel[0],
      stateKind: stateLabel[1],
      canRemove: containerStopped(container.state),
      isOrphan: Boolean(removedInGit),
      canStop: Boolean(removedInGit) && container.state === "running",
    });
  }
  return rows;
}

/** Rótulo/kind de um estado bruto do Docker ("running","exited",...). Porta
 * literal de format/util.luau::container_state. */
function containerStateLabel(state) {
  const lowered = (state || "").toLowerCase();
  if (lowered === "running") return ["running", "ok"];
  if (lowered === "restarting") return ["restarting", "info"];
  if (lowered === "paused") return ["paused", "warn"];
  if (lowered === "created") return ["created", "info"];
  if (lowered === "dead") return ["dead", "bad"];
  return [lowered || "exited", "muted"];
}

/** Porta literal de format/util.luau::container_stopped — só os parados podem
 * ser removidos (o Docker recusa `rm` de um rodando sem force). */
function containerStopped(state) {
  const lowered = (state || "").toLowerCase();
  return lowered !== "running" && lowered !== "restarting" && lowered !== "paused";
}

export function runtimeImageRows(list, term) {
  const searchTerm = (term || "").toLowerCase();
  const sorted = [...(list || [])].sort((left, right) => (left.tags || []).join(",").localeCompare((right.tags || []).join(",")));
  const rows = [];
  for (const image of sorted) {
    const tagStr = (image.tags || []).join(" ");
    if (!matchesTerm(searchTerm, [tagStr, image.project || "", image.service || ""])) continue;
    const inUse = (image.containers || 0) > 0;
    const imageId = (image.id || "").replace(/^sha256:/, "");
    rows.push({
      id: imageId.slice(0, 12),
      idFull: imageId,
      tags: (image.tags || []).length ? image.tags.join(", ") : "<none>",
      size: formatBytes(image.size_bytes),
      created: dateDayMonthHourMinute(image.created),
      project: image.project || "—",
      service: image.service || "—",
      owner: `${image.project || "—"} / ${image.service || "—"}`,
      inUse,
      inUseLabel: inUse ? t("EM USO") : t("SEM USO"),
      inUseKind: inUse ? "ok" : "muted",
    });
  }
  return rows;
}

export function runtimeVolumeRows(list, term) {
  const searchTerm = (term || "").toLowerCase();
  const sorted = [...(list || [])].sort((left, right) => (left.name || "").localeCompare(right.name || ""));
  const rows = [];
  for (const volume of sorted) {
    if (!matchesTerm(searchTerm, [volume.name, volume.driver])) continue;
    rows.push({
      name: volume.name,
      nameFull: volume.name,
      driver: volume.driver,
      mountpoint: volume.mountpoint,
      size: volume.size_bytes != null && volume.size_bytes >= 0 ? formatBytes(volume.size_bytes) : "—",
      inUse: !!volume.in_use,
      inUseLabel: volume.in_use ? t("EM USO") : t("SEM USO"),
      inUseKind: volume.in_use ? "ok" : "muted",
      // Dono (abstração Volume): o serviço, ou de quem era quando o serviço foi apagado.
      isOrphan: !!volume.orphan_of,
      ownerLabel: volume.service
        ? volume.service + (volume.project ? " (" + volume.project + ")" : "") + (volume.has_backup_policy ? " · backup" : "")
        : volume.orphan_of ? t`órfão: ${volume.orphan_of}` : "—",
    });
  }
  return rows;
}

export function runtimeNetworkRows(list, term) {
  const searchTerm = (term || "").toLowerCase();
  const sorted = [...(list || [])].sort((left, right) => (left.name || "").localeCompare(right.name || ""));
  const rows = [];
  for (const network of sorted) {
    if (!matchesTerm(searchTerm, [network.name, network.project || ""])) continue;
    rows.push({
      name: network.name,
      idFull: network.id || "",
      driver: network.driver,
      scope: network.scope,
      project: network.project || "—",
      containers: network.container_count || 0,
      inUse: !!network.in_use,
      inUseLabel: network.in_use ? t("EM USO") : t("SEM USO"),
      inUseKind: network.in_use ? "ok" : "muted",
    });
  }
  return rows;
}

// ── Registry OCI embutido ──────────────────────────────────────────────────
// Porta de format/registry.luau.

/** Lista de repositórios (filtrada pela busca global). */
export function registryRepoRows(list, term) {
  const searchTerm = (term || "").toLowerCase();
  const rows = [];
  for (const item of list || []) {
    if (!matchesTerm(searchTerm, [item.name])) continue;
    rows.push({
      name: item.name,
      tagCount: item.tag_count || 0,
      size: formatBytes(item.size_bytes || 0),
      created: dateDayMonthHourMinute(item.created_at),
    });
  }
  return rows;
}

/** Tags de UM repositório (sem filtro — lista pequena, buscada sob demanda). */
export function registryTagRows(list) {
  return (list || []).map((item) => ({
    tag: item.tag,
    digest: (item.digest || "").slice(0, 12),
    digestFull: item.digest,
    size: formatBytes(item.size_bytes || 0),
    updated: dateDayMonthHourMinute(item.updated_at),
  }));
}

/** Tokens de acesso Basic auth (sem filtro — lista pequena). */
export function registryTokenRows(list) {
  return (list || []).map((item) => ({
    name: item.name,
    scope: item.scope,
    created: dateDayMonthHourMinute(item.created_at),
    lastUsed: item.last_used_at ? dateDayMonthHourMinute(item.last_used_at) : "nunca",
  }));
}

// ── Jobs (one-shot via docker-compose) ───────────────────────────────────
// Porta de format/jobs.luau.

const WEEKDAYS = ["seg", "ter", "qua", "qui", "sex", "sáb", "dom"];

/** Resumo textual de uma `Recurrence?` (nil = só manual). Porta literal de
 * format/jobs.luau::recurrence_label. */
export function recurrenceLabel(recurrence) {
  if (recurrence == null) return t("manual");
  if (recurrence.IntervalHours != null) return t`a cada ${recurrence.IntervalHours}h`;
  if (recurrence.Daily) {
    const padTwoDigits = (value) => String(value).padStart(2, "0");
    return t`diariamente às ${padTwoDigits(recurrence.Daily.hour)}:${padTwoDigits(recurrence.Daily.minute)}`;
  }
  if (recurrence.Weekly) {
    const padTwoDigits = (value) => String(value).padStart(2, "0");
    const weekdayName = t(WEEKDAYS[((recurrence.Weekly.weekday % 7) + 7) % 7] || "?");
    return t`semanalmente ${weekdayName} às ${padTwoDigits(recurrence.Weekly.hour)}:${padTwoDigits(recurrence.Weekly.minute)}`;
  }
  return "—";
}

/** Rótulo/kind da última execução de um job. `run == null` (nunca rodou) /
 * `run.success == null` (rodando agora) / `true`/`false` (ok/falhou). Porta
 * literal de format/jobs.luau::run_status. */
export function jobRunStateLabel(run) {
  if (run == null) return [t("nunca rodou"), "muted"];
  if (run.success == null) return [t("rodando…"), "warn"];
  return run.success ? ["ok", "ok"] : [t("falhou"), "bad"];
}

/** Horas de retenção da limpeza do Docker, do formulário → inteiro >= 0. Vazio
 * ou inválido volta ao padrão (168 = uma semana); `0` é um valor válido (sem
 * filtro de idade). */
export function retentionHours(text) {
  const hours = Number.parseInt(String(text ?? "").trim(), 10);
  if (Number.isNaN(hours)) return 168;
  return Math.max(0, hours);
}

/** Rótulo/cor do aquecimento de um job. `warm` é o `JobWarmStatus` do daemon
 * (fonte única da verdade: aqui só se formata, nunca se deduz). */
export function jobWarmLabel(warm) {
  if (warm?.warming) return [t("aquecendo…"), "warm"];
  if (warm?.warm) return [t("quente"), "warm"];
  return [t("frio"), "cold"];
}

/** Rótulo/cor do aquecimento de um serviço com build. `warm` é o
 * `ServiceWarmStatus` do daemon (fonte única da verdade); `undefined` = o
 * serviço não tem build (imagem pronta, compose) e não mostra selo. */
/** O motivo de "frio" vem do daemon em português, com partes variáveis (a imagem,
 * a data da limpeza). Aqui ele é casado com os formatos conhecidos e traduzido;
 * um motivo desconhecido (daemon mais novo) passa como veio. Igual a
 * `format/jobs.luau::warm_reason` na GUI. */
export function warmReasonText(reason) {
  if (!reason) return "";
  switch (reason) {
    case "nunca aquecido":
      return t("nunca aquecido");
    case "a fonte do serviço mudou desde o último aquecimento":
      return t("a fonte do serviço mudou desde o último aquecimento");
    case "a definição do job mudou desde o último aquecimento":
      return t("a definição do job mudou desde o último aquecimento");
  }
  const image = reason.match(/^a imagem (.+) não está mais no host$/);
  if (image) return t`a imagem ${image[1]} não está mais no host`;
  const cleaned = reason.match(/^o cache de build foi limpo em (.+)$/);
  if (cleaned) return t`o cache de build foi limpo em ${cleaned[1]}`;
  return reason;
}

export function serviceWarmLabel(warm) {
  if (!warm) return ["", ""];
  return jobWarmLabel(warm);
}

/** A situação do repositório Git de um serviço ou job (`repo_refs` do snapshot). Quem julga é o
 * daemon (`health`); aqui só se escreve. Igual a `presentation/repo_refs.luau` na GUI. */
export function repoRefView(repoRef) {
  const view = { hasProblem: false, label: "", kind: "", reason: "", reference: "" };
  if (!repoRef) return view;
  const pinned = repoRef.status === "Pinned" || repoRef.status === "Renamed";
  view.reference = pinned ? t`por ID (${repoRef.repo_id || ""})` : t("só por URL");
  if (repoRef.health === "Broken") {
    view.hasProblem = true;
    view.label = t("repositório inacessível");
    view.kind = "bad";
    if (repoRef.status === "Unavailable") {
      view.reason = t("O provedor Git recusou a credencial. O próximo deploy vai falhar: reconecte a conta Git.");
    } else if ((repoRef.detail || "").includes("OUTRO")) {
      view.reason = t("O endereço gravado agora é de outro repositório. O próximo deploy vai ser interrompido: confira a origem.");
    } else {
      view.reason = t("Repositório não encontrado: foi apagado, ou a conta Git não tem acesso a ele. O próximo deploy vai falhar.");
    }
  } else if (repoRef.health === "Attention") {
    view.hasProblem = true;
    view.label = t("conferir repositório");
    view.kind = "warn";
    view.reason = t`O endereço gravado redireciona para ${repoRef.full_name || "?"}. Se é o repositório certo, rode no servidor: sudo rustploy-cli repos fix`;
  }
  return view;
}

/** Tela global "Jobs": uma linha por job, de todos os projetos.
 * `inflight` (opcional): `store.jobsInflight` — job_id → true entre o click
 * em "Rodar agora" e a confirmação do servidor (ver app.js::jobRunNow). Sem
 * isso, `running` só reflete o snapshot já confirmado pelo daemon, deixando
 * o botão clicável durante todo o round-trip da RPC — como os dois call
 * sites (schedules.js/project_detail.js) são `get` do Alpine, passar
 * `store.jobsInflight` aqui é suficiente pra eles recomputarem sozinhos
 * assim que o objeto mutar (reatividade do Proxy do Alpine). */
export function jobSummaryRows(list, term, inflight) {
  const searchTerm = (term || "").toLowerCase();
  const rows = [];
  for (const item of list || []) {
    const job = item.job;
    if (!matchesTerm(searchTerm, [job.name, job.description || "", item.project_name, item.trigger_service_name || ""])) continue;
    const [lastRunLabel, lastRunKind] = jobRunStateLabel(item.last_run);
    const [warmLabel, warmKind] = jobWarmLabel(item.warm);
    rows.push({
      id: job.id,
      name: job.name,
      description: job.description || "",
      descriptionLine: (job.description || "").split("\n").find((line) => line.trim()) || "",
      project: item.project_name,
      owner: item.trigger_service_name ? `${item.project_name} / ${item.trigger_service_name}` : item.project_name,
      recurrence: recurrenceLabel(job.recurrence),
      hasRecurrence: !!job.recurrence,
      enabled: job.enabled,
      enabledLabel: job.enabled ? t("Pausar") : t("Ativar"),
      lastRunLabel,
      lastRunKind,
      // `running`: usado pra desativar/trocar o botão "Rodar agora" enquanto
      // o job_run em voo não termina. `lastRunKind === "warn"` é o estado
      // CONFIRMADO pelo servidor; `inflight[job.id]` cobre o intervalo entre
      // o click e essa confirmação chegar.
      running: lastRunKind === "warn" || !!(inflight && inflight[job.id]),
      lastRunId: item.last_run ? item.last_run.id : "",
      nextRunAt: job.next_run_at ? dateDayMonthHourMinute(job.next_run_at) : "—",
      isWarm: !!item.warm?.warm,
      isWarming: !!item.warm?.warming,
      warmLabel,
      warmKind,
      warmReason: warmReasonText(item.warm?.reason),
      warmedAtLabel: item.warm?.warmed_at ? dateDayMonthHourMinute(item.warm.warmed_at) : "",
    });
  }
  return rows;
}

// ── Settings (Web Server / Git / Sync) ───────────────────────────

/** Redirect URI do OAuth (`{base}/oauth/{gitea|github}/callback`). Porta
 * literal de helpers.luau::oauth_redirect_uri. */
export function oauthRedirectUri(base, kind) {
  const providerSegment = kind === "github" ? "github" : "gitea";
  const trimmedBase = (base || "").trim().replace(/\/+$/, "");
  if (trimmedBase === "") return t`<URL pública do daemon indisponível>/oauth/${providerSegment}/callback`;
  return `${trimmedBase}/oauth/${providerSegment}/callback`;
}

function gitKindLabel(kind) {
  if (kind === "Github") return "GitHub";
  if (kind === "Gitea") return "Gitea";
  return kind || "Git";
}

/** Porta literal de format/git.luau::git_providers. */
export function gitProviderRows(list) {
  return (list || []).map((item) => {
    const login = item.account?.login;
    const connected = login != null;
    return {
      id: item.id,
      name: item.name,
      kind: gitKindLabel(item.kind),
      display: connected ? `${item.name || ""} (@${login})` : t`${item.name || ""} — não conectado`,
      baseUrl: item.base_url,
      authMode: item.auth_mode === "OAuth" ? "OAuth2" : "PAT",
      account: connected ? `@${login}` : t("(pendente — autorize no navegador)"),
      connected,
    };
  });
}

// ── Limpeza automática de Docker (Settings → Manutenção) ──────────────────
// Porta de format/runtime_cleanup.luau — ver docs/arquivo/plano-limpeza-automatica-docker.md.

const DOCKER_CLEANUP_LABELS = {
  containers: "containers",
  images: "imagens",
  volumes: "volumes",
  networks: "redes",
  build_cache: t("cache de build"),
};

export function runtimeCleanupResourceLabel(name) {
  return DOCKER_CLEANUP_LABELS[name] || name;
}

/** `lr`: `RuntimeCleanupLastRun?` (`{ at, results: [{ resource, count,
 * reclaimed_bytes, error }] }`). `null`/`undefined` = nunca rodou. */
export function runtimeCleanupLastRunSummary(lastRun) {
  if (!lastRun) return t("ainda não rodou");
  let totalBytes = 0;
  let anyError = false;
  const parts = (lastRun.results || []).map((result) => {
    totalBytes += result.reclaimed_bytes || 0;
    if (result.error != null) {
      anyError = true;
      return t`${runtimeCleanupResourceLabel(result.resource)}: erro`;
    }
    return `${runtimeCleanupResourceLabel(result.resource)} ${result.count || 0}`;
  });
  const head = t`${dateDayMonthHourMinuteSecond(lastRun.at)} · ${formatBytes(totalBytes)} liberados`;
  if (parts.length === 0) return head;
  let suffix = ` (${parts.join(", ")})`;
  if (anyError) suffix += t(" — alguns recursos falharam, ver logs do daemon");
  return head + suffix;
}

/** Deploy Engine: "Histórico 24h". */
export function deployEngineRecentRows(recent) {
  return (recent || []).map((info) => {
    const [label, kind] = stateLabelKind(info.state);
    let icon = "○";
    if (info.state === "Live") icon = "✓";
    else if (info.state === "Failed") icon = "✕";
    return {
      icon,
      serviceId: info.service_id,
      service: itemLabel(info),
      isWarm: info.kind === "Warm",
      project: info.project_name,
      stateLabel: label,
      stateKind: kind,
      duration: formatSeconds(info.elapsed_secs),
      start: timeHms(info.started_at),
    };
  });
}

/** Histórico de execuções de um job (`JobRunHistory`). */
export function jobRunRows(runs) {
  return (runs || []).map((run) => {
    const [label, kind] = jobRunStateLabel(run);
    return {
      id: run.id,
      label,
      kind,
      startedAt: dateDayMonthHourMinute(run.started_at),
      finishedAt: run.finished_at ? dateDayMonthHourMinute(run.finished_at) : "—",
      exitCode: run.exit_code ?? "—",
    };
  });
}

/** Os nomes das pastas do sistema: "Infra" (a seção e o projeto que a hospeda) e "Projects", que
 * em português se chama "Projetos". Nenhum projeto da pessoa os usa, em qualquer caixa. O daemon
 * recusa do mesmo jeito. */
const RESERVED_PROJECT_NAMES = ["Infra", "Projects", "Projetos"];

function reservedProjectName(name) {
  const typed = String(name || "").trim().toLowerCase();
  return RESERVED_PROJECT_NAMES.find((reserved) => reserved.toLowerCase() === typed);
}

export function isReservedProjectName(name) {
  return !!reservedProjectName(name);
}

export function reservedProjectNameError(name) {
  return t`"${reservedProjectName(name)}" é um nome reservado do sistema. Escolha outro nome.`;
}

/** As branches com a que já está escolhida no meio, mesmo que a conta não a devolva: senão o
 * select a trocaria em silêncio. */
export function withBranch(branches, chosen) {
  const list = branches || [];
  return !chosen || list.some((branch) => branch.name === chosen) ? list : [{ name: chosen }, ...list];
}
