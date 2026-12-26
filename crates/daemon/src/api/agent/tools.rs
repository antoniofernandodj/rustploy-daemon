//! As ferramentas do agente: os caminhos frequentes já resolvidos ("deployou?
//! por quê não?", "qual é o id deste serviço?") mais o `rpc` cru.
//!
//! Servidas pelo MCP (`mcp.rs`). Chamam [`dispatch`] direto, em processo — a
//! antiga ponte da GUI fazia o mesmo por HTTP. A lógica de desfecho e o índice
//! de serviços vieram de lá (`rustploy-gui/src/agent/routes.rs`, removido).

use std::time::{Duration, Instant};

use crate::protocol::Command;
use serde_json::{Value, json};

use crate::api::agent::redigir::{redigir_resposta, restaurar_envs, sobrou_mascara};
use crate::api::dispatch::dispatch;
use crate::bootstrap::state::AppState;

/// De quanto em quanto tempo o `wait` de um deploy reconsulta o histórico.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Teto do `timeout_s` aceito em `deploy`.
const MAX_WAIT: Duration = Duration::from_secs(3600);

#[derive(Debug)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("bad_request", message)
    }
}

/// Uma ferramenta: nome, descrição para o agente e o JSON Schema dos argumentos.
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: fn() -> Value,
}

fn no_arguments() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "deploy_guide",
        description: "LEIA ANTES de criar ou publicar qualquer coisa (projeto, serviço, banco, \
                      fila, job): roteiro para subir um repositório com segurança — o que ler \
                      no código, reaproveitar a infra que já existe, segredos, e lint, testes, \
                      migrações e seed em jobs. Oriente a pessoa e só execute o que ela aprovar.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "manual",
        description: "O manual completo do agente rustploy (markdown). Leia primeiro se \
                      o seu cliente não mostrou as instruções do servidor.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "status",
        description: "Versão/uptime do daemon e o estado da fila global de deploys.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "list_services",
        description: "Índice achatado projeto→serviço: service_id, nome, projeto, status, \
                      origem da imagem, porta e a descrição (primeira linha; o texto inteiro \
                      vem no ServiceGet). Leia a descrição antes de mexer num serviço; \
                      quando aprender algo que o próximo precisaria saber, atualize-a com \
                      rpc ServiceDescriptionSet.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "list_jobs",
        description: "Índice dos jobs (tarefas one-shot) de todos os projetos: job_id, nome, \
                      projeto, agendamento, última execução e a descrição (primeira linha; o \
                      texto inteiro vem no rpc JobListAll). Leia a descrição antes de rodar um \
                      job: alguns apagam dados. Atualize-a com rpc JobDescriptionSet.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "list_deploys",
        description: "Últimos deploys de todos os serviços com o desfecho resolvido: \
                      ok=true (Live), ok=false (Failed, com `error` = a causa), ok=null \
                      (em andamento, ou Stopped/Pruning, que não são falha).",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 20 }
                }
            })
        },
    },
    ToolSpec {
        name: "deploy",
        description: "Dispara o deploy de um serviço e, com wait=true (padrão), só responde \
                      quando ele terminar — com ok, error e o fim do build log. Uma chamada \
                      responde 'funcionou?' e 'por quê não?'.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "service_id": { "type": "string", "description": "id do serviço (svc_…)" },
                    "service": { "type": "string", "description": "nome do serviço; recusado se ambíguo entre projetos" },
                    "wait": { "type": "boolean", "default": true },
                    "timeout_s": { "type": "integer", "default": 900, "maximum": 3600 },
                    "log_tail": { "type": "integer", "default": 40, "maximum": 500 }
                }
            })
        },
    },
    ToolSpec {
        name: "build_logs",
        description: "Build log de um deployment paginado por cursor. Passe o next_after \
                      da resposta anterior para pegar só as linhas novas.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "deployment_id": { "type": "string" },
                    "after": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 5000, "default": 500 }
                },
                "required": ["deployment_id"]
            })
        },
    },
    ToolSpec {
        name: "ingress_routes",
        description: "Tabela de rotas VIVA do proxy reverso (domínios e portas → ip:porta). \
                      É o diagnóstico de um domínio respondendo 502.",
        input_schema: no_arguments,
    },
    ToolSpec {
        name: "ingress_reconcile",
        description: "Recalcula as rotas do proxy a partir dos containers que existem de fato, \
                      sem redeploy, e devolve a tabela já corrigida.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "service_id": { "type": "string", "description": "omitido = todos os serviços" }
                }
            })
        },
    },
    ToolSpec {
        name: "rpc",
        description: "Executa QUALQUER Command do protocolo do daemon e devolve a Response. \
                      Codificação serde externally-tagged: variante com campos é objeto de \
                      uma chave ({\"ServiceGet\":{\"id\":\"svc_…\"}}), sem campos é a string \
                      nua (\"ProjectList\"). Ver a seção de comandos do manual.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": ["string", "object"],
                        "description": "o Command: variante sem campos é a string com o nome (ProjectList); com campos, o objeto {\"DeployHistory\":{\"service_id\":\"svc_…\",\"limit\":3}}. Texto JSON também é aceito."
                    }
                },
                "required": ["command"]
            })
        },
    },
];

/// Executa a ferramenta `name`.
pub async fn call(state: &AppState, name: &str, args: &Value) -> Result<Value, ToolError> {
    match name {
        "manual" => Ok(json!({ "manual": super::MANUAL })),
        "deploy_guide" => Ok(json!({ "guide": super::DEPLOY_GUIDE })),
        "status" => status(state).await,
        "list_services" => {
            let lista = service_index(&snapshot(state).await?);
            Ok(json!({ "count": lista.len(), "services": lista }))
        }
        "list_jobs" => {
            let resposta = rpc_expect(state, json!("JobListAll"), "JobSummaries").await?;
            let lista = job_index(&resposta);
            Ok(json!({ "count": lista.len(), "jobs": lista }))
        }
        "list_deploys" => list_deploys(state, args).await,
        "deploy" => deploy(state, args).await,
        "build_logs" => build_logs(state, args).await,
        "ingress_routes" => rpc_expect(state, json!("IngressRoutes"), "IngressRoutes").await,
        "ingress_reconcile" => {
            let service_id = args.get("service_id").and_then(Value::as_str);
            rpc_expect(
                state,
                json!({ "IngressReconcile": { "service_id": service_id } }),
                "IngressRoutes",
            )
            .await
        }
        "rpc" => {
            let command = args
                .get("command")
                .cloned()
                .ok_or_else(|| ToolError::bad_request("informe \"command\""))?;
            rpc(state, command).await
        }
        outro => Err(ToolError::new(
            "no_such_tool",
            format!("ferramenta {outro:?} não existe — veja tools/list"),
        )),
    }
}

/// Comandos que o agente (MCP/`rpc`) **nunca** pode executar, qualquer que seja a configuração.
/// Devolve o motivo, que vai na mensagem de erro. Regra de fundo (docs/plano-credenciais-cifradas-
/// e-storage.md, Fase A): o agente nunca recebe o valor de um secret. O que *devolve* valor
/// (`SecretReveal`, token do registry, exportar com valores) fica proibido; o que apenas *carrega*
/// valor em respostas comuns é mascarado em `redigir`.
fn proibido_ao_agente(cmd: &Command) -> Option<&'static str> {
    match cmd {
        Command::SecretReveal { .. } => {
            Some("revelar segredos é ação de uma pessoa na GUI/webui, não do agente")
        }
        // Secret → env cria um `Plain`: o valor passaria a aparecer em `ServiceGet`.
        Command::SecretMove {
            op: crate::protocol::SecretMoveOp::SecretToEnv,
            ..
        } => Some(
            "converter um secret em variável em claro expõe o valor: é ação de uma pessoa na GUI/webui",
        ),
        // A resposta traz o segredo do token em texto plano, uma única vez.
        Command::RegistryTokenCreate { .. } => Some(
            "o token do registry é devolvido em texto plano: crie-o na GUI/webui e entregue-o direto ao cliente que vai usá-lo",
        ),
        Command::ServiceExport {
            include_values: true,
            ..
        } => Some(
            "exportar um serviço com valores leva as variáveis em claro: use `include_values: false` ou peça a uma pessoa na GUI/webui",
        ),
        Command::StateGitResolve { .. } => Some(
            "resolver um histórico divergido descarta um dos lados: é decisão de uma pessoa na GUI/webui",
        ),
        // Marcar uma suspeita como "não é segredo" tira a trava que impede valor em claro de ir
        // para o git: quem decide isso é uma pessoa, não o agente.
        Command::InfraAuditAllow { .. } => Some(
            "liberar uma suspeita da auditoria (\"isto não é segredo\") é decisão de uma pessoa na GUI/webui",
        ),
        // A chave secreta do S3 viajaria pela conversa; e o teste/rascunho a traz também.
        Command::BackupDestinationSet { .. } | Command::BackupDestinationTest { .. } => Some(
            "configurar o destino S3 leva a chave secreta: é ação de uma pessoa na GUI/webui (Settings → Backups)",
        ),
        // Leva a senha do e-mail; e quem escolhe para onde o servidor escreve é uma pessoa: um agente
        // enganado mandaria conteúdo daqui para qualquer endereço.
        Command::EmailSettingsSet { .. }
        | Command::EmailSettingsTest { .. }
        | Command::EmailSettingsClear
        | Command::EmailRecipientSave { .. }
        | Command::EmailRecipientDelete { .. } => Some(
            "o servidor de e-mail e os destinatários são cadastrados por uma pessoa na GUI/webui (Settings → E-mail); nos lembretes, escolha entre os destinatários de `EmailSettingsGet`",
        ),
        // Leva a chave privada de recuperação e um token de git, e restaura/sobe um servidor inteiro.
        Command::ServerRecoverStart { .. }
        | Command::ServerRecoverStatus
        | Command::ServerRecoverRun
        | Command::ServerRecoverCancel => Some(
            "recuperar um servidor leva a chave de recuperação e um token: é ação de uma pessoa na GUI/webui (Settings → Recuperar)",
        ),
        // A resposta traz a chave privada de recuperação, uma única vez: é a chave-mestra do que foi cifrado.
        Command::RecoveryKeyGenerate { .. } => Some(
            "gerar a chave de recuperação devolve a chave privada uma única vez: é ação de uma pessoa na GUI/webui (Settings → Chave de recuperação), que a baixa na hora",
        ),
        // Substitui os dados atuais (restaurar) ou apaga o único backup (apagar): decisão de uma pessoa.
        Command::ServiceBackupRestore { .. } | Command::ServiceBackupDelete { .. } => Some(
            "restaurar substitui os dados do serviço e apagar remove um backup: é decisão de uma pessoa na GUI/webui (aba Dados)",
        ),
        // Abre um secret aqui e o sela para a chave pública que vier no pedido: com uma chave
        // escolhida por quem chama, isso é revelar. Só a chave mestra (outro daemon, na cópia).
        Command::SecretSealedExport { .. } => Some(
            "selar um secret para uma chave escolhida por quem chama equivale a revelá-lo: use RemoteSecretCopy, que escolhe o destino pelo cadastro",
        ),
        Command::RemoteRpc { command, .. } => proibido_ao_agente(command),
        _ => None,
    }
}

/// Aceita o `command` como valor JSON **ou** como texto JSON. Alguns clientes MCP
/// entregam o argumento como texto: `"\"JobListAll\""` em vez de `"JobListAll"`, ou
/// `"{\"ServiceGet\":…}"` em vez do objeto. Uma string que (sem espaços nas pontas)
/// começa com `"` ou `{` é decodificada uma vez; o resto passa como veio (`"ProjectList"`).
pub(crate) fn normalize_command(command: Value) -> Value {
    if let Value::String(texto) = &command {
        let t = texto.trim();
        if (t.starts_with('"') || t.starts_with('{'))
            && let Ok(decodificado) = serde_json::from_str::<Value>(t)
        {
            return decodificado;
        }
        if t.len() != texto.len() {
            return Value::String(t.to_string());
        }
    }
    command
}

/// Executa um `Command` (em JSON) e converte `Response::Err` em falha.
pub async fn rpc(state: &AppState, command: Value) -> Result<Value, ToolError> {
    let command = normalize_command(command);
    let legacy_names = crate::protocol::legacy::is_legacy_command(&command);
    let response = rpc_current(state, command).await?;
    Ok(if legacy_names {
        crate::protocol::legacy::legacy_response(response)
    } else {
        response
    })
}

async fn rpc_current(state: &AppState, command: Value) -> Result<Value, ToolError> {
    let mut cmd: Command = serde_json::from_value(command.clone())
        .map_err(|e| ToolError::bad_request(format!("Command inválido: {e}")))?;
    crate::api::handlers::remote_network::keep_remote_links_if_omitted(state, &command, &mut cmd)
        .await;
    // Atualizar derruba a API e troca o binário: é decisão de uma pessoa, na UI. O agente só
    // pode se o dono ligar `[update] allow_agent_apply` no config.toml.
    if matches!(
        cmd,
        Command::ApplyUpdate { .. } | Command::UpdateRollback | Command::ApplyAppUpdate
    ) && !state.update_applier.allow_agent_apply()
    {
        return Err(ToolError::new(
            "forbidden",
            "atualizar o daemon não é permitido ao agente: ligue `allow_agent_apply = true` em [update] \
             no config.toml, ou peça a uma pessoa que use Settings → Atualizações",
        ));
    }
    if let Some(motivo) = proibido_ao_agente(&cmd) {
        return Err(ToolError::new("forbidden", motivo));
    }
    // Chave de visitante (há uma mestra configurada): o nível dela limita o que vale; a mestra e a chave
    // única de sempre não passam por aqui.
    if let Some(nivel) = super::policy::current_level() {
        super::policy::check(&cmd, nivel).map_err(|m| ToolError::new("forbidden", m))?;
        if nivel < super::policy::Level::Admin {
            match &cmd {
                Command::ServiceUpdate { id, spec } => {
                    verificar_servico_congelado(state, id, spec).await?
                }
                Command::JobUpdate {
                    id,
                    compose,
                    git_source,
                    main_service,
                    ..
                } => verificar_job_congelado(state, id, compose, git_source, main_service).await?,
                // No remoto não dá para conferir os campos congelados daqui: um operador não troca
                // o spec de um serviço remoto (deployar e gerar secret, sim).
                Command::RemoteRpc { command, .. }
                    if matches!(command.as_ref(), Command::ServiceUpdate { .. }) =>
                {
                    return Err(ToolError::new(
                        "forbidden",
                        "alterar um serviço remoto exige o nível `admin`",
                    ));
                }
                _ => {}
            }
        }
    }
    restaurar_mascaras(state, &mut cmd).await?;
    let nova_instancia = produto_criado(&cmd);
    let mut resposta = serde_json::to_value(
        // No heap: o future do `dispatch` é enorme (um `match` com todo
        // handler), e aninhado no da ferramenta estourava a pilha da thread
        // tokio em build debug — `Snapshot` despacha outros comandos por dentro.
        Box::pin(dispatch(state.clone(), cmd)).await,
    )
    .map_err(|e| ToolError::new("encode_failed", e.to_string()))?;

    if let Some(err) = resposta.get("Err") {
        let code = err.get("code").and_then(Value::as_str).unwrap_or("?");
        let message = err.get("message").and_then(Value::as_str).unwrap_or("");
        return Err(ToolError::new(
            "daemon_command_error",
            format!("{code}: {message}"),
        ));
    }
    redigir_resposta(&mut resposta);
    if let Some(produto) = nova_instancia {
        avisar_instancia_existente(state, &produto, &mut resposta).await;
    }
    Ok(resposta)
}

/// O motor que um comando está subindo como instância nova (banco, fila ou storage).
fn produto_criado(cmd: &Command) -> Option<String> {
    match cmd {
        Command::WizardCreate(req) | Command::InfraCreate(req)
            if matches!(req.kind.as_str(), "database" | "broker" | "storage") =>
        {
            Some(req.id.clone())
        }
        _ => None,
    }
}

/// Se já havia uma instância compartilhada do mesmo motor, a resposta diz qual: vale mesmo para o
/// agente que não leu o roteiro. Não desfaz nem recusa nada.
async fn avisar_instancia_existente(state: &AppState, produto: &str, resposta: &mut Value) {
    let novo = resposta["Service"]["id"].as_str().unwrap_or("").to_string();
    let Ok(servicos) = crate::store::services::list_all(&state.db).await else {
        return;
    };
    let existentes: Vec<String> = servicos
        .iter()
        .filter(|s| s.id != novo && (s.spec.shared.is_some() || crate::features::infra::is_item(s)))
        .filter(|s| s.spec.product.as_deref() == Some(produto))
        .map(|s| format!("{} ({})", s.spec.name, s.id))
        .collect();
    if existentes.is_empty() {
        return;
    }
    // Redis não tem database por projeto: o que se concede é o acesso à instância.
    let como = if produto == "redis" {
        "dar ao projeto o acesso a ela (SharedAccessGrant)"
    } else {
        "criar um recurso nela (ManagedDatabaseCreate com deliver: true)"
    };
    if let Some(objeto) = resposta.as_object_mut() {
        objeto.insert(
            "aviso".into(),
            json!(format!(
                "Já havia instância compartilhada de {produto}: {}. Diga isso à pessoa: em geral \
                 é melhor {como} e, se \
                 ela concordar, apagar a instância que acabou de ser criada.",
                existentes.join(", ")
            )),
        );
    }
}

/// O agente só vê as envs mascaradas (`redigir`), e `ServiceUpdate`/`ProjectEnvSet` substituem
/// tudo: sem isto, `ServiceGet` → editar → `ServiceUpdate` gravaria `***` por cima da senha real.
/// Devolve o valor original quando o que chega é a versão mascarada dele; se sobrar mascara sem
/// original (valor que o agente nunca viu), recusa em vez de corromper.
async fn restaurar_mascaras(state: &AppState, cmd: &mut Command) -> Result<(), ToolError> {
    let recusar = |chave: &str| {
        ToolError::bad_request(format!(
            "a variável {chave} chegou com o valor mascarado (`***`) e não há valor anterior para \
             restaurar. O agente não vê esse valor: envie o valor novo, ou use um secret"
        ))
    };
    match cmd {
        Command::ServiceUpdate { id, spec } => {
            if let Ok(Some(atual)) = crate::store::services::get(&state.db, id).await {
                restaurar_envs(&mut spec.env_vars, &atual.spec.env_vars);
            }
            if let Some(chave) = sobrou_mascara(&spec.env_vars) {
                return Err(recusar(chave));
            }
        }
        Command::ProjectEnvSet {
            project_id,
            env_vars,
            ..
        } => {
            if let Ok(Some(atual)) = crate::store::projects::get(&state.db, project_id).await {
                restaurar_envs(env_vars, &atual.env_vars);
            }
            if let Some(chave) = sobrou_mascara(env_vars) {
                return Err(recusar(chave));
            }
        }
        // Sem original para comparar aqui: só impede gravar o literal mascarado.
        Command::ServiceCreate(spec) => {
            if let Some(chave) = sobrou_mascara(&spec.env_vars) {
                return Err(recusar(chave));
            }
        }
        Command::JobCreate { env_vars, .. } => {
            if let Some(chave) = sobrou_mascara(env_vars) {
                return Err(recusar(chave));
            }
        }
        // `JobUpdate` substitui o job inteiro, como o `ServiceUpdate`: o agente vê as variáveis
        // sensíveis como `***` e as devolve assim. Sem restaurar o valor real, ele não conseguia
        // editar (nem ligar/desligar) um job com senha em claro.
        Command::JobUpdate { id, env_vars, .. } => {
            if let Ok(Some(atual)) = crate::store::job::get(&state.db, id).await {
                restaurar_envs(env_vars, &atual.env_vars);
            }
            if let Some(chave) = sobrou_mascara(env_vars) {
                return Err(recusar(chave));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Um visitante abaixo de `admin` não muda o que um serviço **roda** (fonte, comando, volumes…): isso é
/// criar código novo no servidor. Compara o spec novo com o atual.
async fn verificar_servico_congelado(
    state: &AppState,
    id: &str,
    novo: &crate::domain::ServiceSpec,
) -> Result<(), ToolError> {
    let Ok(Some(atual)) = crate::store::services::get(&state.db, id).await else {
        return Ok(()); // serviço que não existe: o handler responde NotFound
    };
    // Cliente que não conhece o `repo_id` não está mudando a fonte: compara com o que seria gravado.
    let mut novo = novo.clone();
    crate::domain::merge_service_repo_id(&atual.spec.source, &mut novo.source);
    let (a, n) = (
        serde_json::to_value(&atual.spec).unwrap_or(Value::Null),
        serde_json::to_value(&novo).unwrap_or(Value::Null),
    );
    let mudou = super::policy::frozen_spec_changes(&a, &n);
    if mudou.is_empty() {
        return Ok(());
    }
    Err(ToolError::new(
        "forbidden",
        format!(
            "a chave de visitante não muda o que o serviço roda: {} (nível `admin`). Variáveis, domínios, \
             réplicas, healthcheck e recursos podem ser editados.",
            mudou.join(", ")
        ),
    ))
}

/// Idem para um job: o operador liga/desliga, renomeia e edita variáveis e recorrência, mas não muda o
/// que ele roda (`compose`, fonte git, serviço principal).
async fn verificar_job_congelado(
    state: &AppState,
    id: &str,
    compose: &str,
    git_source: &Option<crate::domain::JobGitSource>,
    main_service: &str,
) -> Result<(), ToolError> {
    let Ok(Some(atual)) = crate::store::job::get(&state.db, id).await else {
        return Ok(());
    };
    let mut git_source = git_source.clone();
    crate::domain::merge_job_repo_id(atual.git_source.as_ref(), git_source.as_mut());
    let a = serde_json::to_value(&atual).unwrap_or(Value::Null);
    let n = json!({ "compose": compose, "git_source": git_source, "main_service": main_service });
    let mudou = super::policy::frozen_job_changes(&a, &n);
    if mudou.is_empty() {
        return Ok(());
    }
    Err(ToolError::new(
        "forbidden",
        format!(
            "a chave de visitante não muda o que o job roda: {} (nível `admin`). Nome, variáveis, recorrência \
             e ligado/desligado podem ser editados.",
            mudou.join(", ")
        ),
    ))
}

/// Como [`rpc`], mas exige a variante `variante` e devolve só o payload dela.
async fn rpc_expect(state: &AppState, command: Value, variante: &str) -> Result<Value, ToolError> {
    let resposta = rpc(state, command).await?;
    resposta.get(variante).cloned().ok_or_else(|| {
        ToolError::new(
            "unexpected_response",
            format!("esperava Response::{variante}, veio {resposta}"),
        )
    })
}

async fn status(state: &AppState) -> Result<Value, ToolError> {
    let daemon = rpc_expect(state, json!("DaemonStatus"), "DaemonStatus").await?;
    let engine = rpc_expect(state, json!("DeployEngineStatus"), "DeployEngineStatus").await?;
    Ok(json!({ "daemon": daemon, "deploy_engine": engine }))
}

/// `Snapshot` devolve JSON **dentro** de uma string.
async fn snapshot(state: &AppState) -> Result<Value, ToolError> {
    let texto = Box::pin(crate::api::http::snapshot(state)).await;
    let mut v: Value = serde_json::from_str(&texto).map_err(|e| {
        ToolError::new(
            "unexpected_response",
            format!("snapshot não é JSON válido: {e}"),
        )
    })?;
    // O snapshot não passa pelo `rpc`: mesma redação.
    redigir_resposta(&mut v);
    Ok(v)
}

async fn list_deploys(state: &AppState, args: &Value) -> Result<Value, ToolError> {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 200);
    let sumarios = rpc_expect(
        state,
        json!({ "RecentDeployments": { "limit": limit } }),
        "DeploymentSummaries",
    )
    .await?;
    let lista: Vec<Value> = sumarios
        .as_array()
        .map(|a| a.iter().map(compact_summary).collect())
        .unwrap_or_default();
    Ok(json!({ "count": lista.len(), "deployments": lista }))
}

async fn deploy(state: &AppState, args: &Value) -> Result<Value, ToolError> {
    let service_id = resolve_service(state, args).await?;
    let esperar = args.get("wait").and_then(Value::as_bool).unwrap_or(true);
    let log_tail = args
        .get("log_tail")
        .and_then(Value::as_u64)
        .unwrap_or(40)
        .min(500) as usize;
    let limite = args
        .get("timeout_s")
        .and_then(Value::as_u64)
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(900))
        .min(MAX_WAIT);

    let dep = rpc_expect(
        state,
        json!({ "DeployStart": { "service_id": service_id } }),
        "Deployment",
    )
    .await?;
    let deployment_id = dep
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    if !esperar {
        return Ok(json!({
            "deployment_id": deployment_id,
            "service_id": service_id,
            "state": dep.get("state").cloned().unwrap_or(Value::Null),
            "waited": false,
            "hint": "acompanhe com list_deploys ou build_logs(deployment_id, after)",
        }));
    }

    let (final_dep, expirou) = wait_for_outcome(state, &service_id, &deployment_id, limite).await?;

    let (log, total) = if log_tail > 0 {
        let linhas = build_log_lines(state, &deployment_id)
            .await
            .unwrap_or_default();
        let total = linhas.len();
        let inicio = total.saturating_sub(log_tail);
        (linhas[inicio..].to_vec(), total)
    } else {
        (Vec::new(), 0)
    };

    let mut out = compact_deployment(&final_dep);
    if let Value::Object(m) = &mut out {
        m.insert("waited".into(), json!(true));
        m.insert("timed_out".into(), json!(expirou));
        m.insert("log_tail".into(), json!(log));
        m.insert("log_cursor".into(), json!(total));
    }
    Ok(out)
}

/// Aceita o id direto (`service_id`) ou o nome (`service`).
async fn resolve_service(state: &AppState, args: &Value) -> Result<String, ToolError> {
    if let Some(id) = args
        .get("service_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(id.to_owned());
    }

    let nome = args
        .get("service")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::bad_request("informe \"service_id\" ou \"service\" (nome)"))?;

    let indice = service_index(&snapshot(state).await?);
    let casos: Vec<&Value> = indice
        .iter()
        .filter(|s| {
            s.get("name")
                .and_then(Value::as_str)
                .map(|n| n.eq_ignore_ascii_case(nome))
                .unwrap_or(false)
        })
        .collect();

    match casos.as_slice() {
        [um] => Ok(um
            .get("service_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()),
        [] => Err(ToolError::new(
            "no_such_service",
            format!("nenhum serviço chamado {nome:?} — veja list_services"),
        )),
        varios => Err(ToolError::bad_request(format!(
            "{:?} existe em {} projetos — mande \"service_id\". Candidatos: {}",
            nome,
            varios.len(),
            varios
                .iter()
                .filter_map(|s| {
                    Some(format!(
                        "{}={}",
                        s.get("project")?.as_str()?,
                        s.get("service_id")?.as_str()?
                    ))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Reconsulta o histórico até o deployment chegar a um estado terminal (ou o
/// prazo acabar).
async fn wait_for_outcome(
    state: &AppState,
    service_id: &str,
    deployment_id: &str,
    limite: Duration,
) -> Result<(Value, bool), ToolError> {
    let comeco = Instant::now();
    let mut ultimo: Option<Value> = None;

    loop {
        let historico = rpc_expect(
            state,
            json!({ "DeployHistory": { "service_id": service_id, "limit": 10 } }),
            "Deployments",
        )
        .await?;

        let atual = historico.as_array().and_then(|a| {
            a.iter()
                .find(|d| d.get("id").and_then(Value::as_str) == Some(deployment_id))
                .cloned()
        });

        if let Some(dep) = atual {
            if is_terminal(&dep) {
                return Ok((dep, false));
            }
            ultimo = Some(dep);
        }

        if comeco.elapsed() >= limite {
            let dep = ultimo.unwrap_or_else(
                || json!({ "id": deployment_id, "service_id": service_id, "state": "Unknown" }),
            );
            return Ok((dep, true));
        }

        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn build_logs(state: &AppState, args: &Value) -> Result<Value, ToolError> {
    let deployment_id = args
        .get("deployment_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::bad_request("informe \"deployment_id\""))?;
    let linhas = build_log_lines(state, deployment_id).await?;
    let total = linhas.len();
    let after = (args.get("after").and_then(Value::as_u64).unwrap_or(0) as usize).min(total);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(500)
        .clamp(1, 5000) as usize;
    let fim = (after + limit).min(total);

    Ok(json!({
        "deployment_id": deployment_id,
        "total": total,
        "after": after,
        "next_after": fim,
        "has_more": fim < total,
        "lines": &linhas[after..fim],
    }))
}

async fn build_log_lines(state: &AppState, deployment_id: &str) -> Result<Vec<String>, ToolError> {
    let bruto = rpc_expect(
        state,
        json!({ "GetBuildLogs": { "deployment_id": deployment_id } }),
        "BuildLogs",
    )
    .await?;
    Ok(bruto
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| l.get("line").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default())
}

/// `DeploymentSummary` → linha compacta com o desfecho resolvido.
fn compact_summary(sum: &Value) -> Value {
    let dep = sum.get("deployment").unwrap_or(&Value::Null);
    let mut out = compact_deployment(dep);
    if let Value::Object(m) = &mut out {
        if let Some(n) = sum.get("service_name") {
            m.insert("service".into(), n.clone());
        }
        if let Some(p) = sum.get("project_name") {
            m.insert("project".into(), p.clone());
        }
    }
    out
}

/// `Deployment` → o que interessa a quem só quer saber como acabou.
fn compact_deployment(dep: &Value) -> Value {
    let estado = dep
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("Unknown");

    json!({
        "deployment_id": dep.get("id").cloned().unwrap_or(Value::Null),
        "service_id": dep.get("service_id").cloned().unwrap_or(Value::Null),
        "image": dep.get("image").cloned().unwrap_or(Value::Null),
        "state": estado,
        "ok": outcome_ok(estado),
        "error": failure_reason(dep),
        "started_at": dep.get("started_at").cloned().unwrap_or(Value::Null),
        "finished_at": dep.get("finished_at").cloned().unwrap_or(Value::Null),
    })
}

/// `true` = no ar, `false` = falhou, `null` = ainda não decidiu. `Stopped` e
/// `Pruning` são terminais sem desfecho: chamá-los de falha seria mentira.
fn outcome_ok(estado: &str) -> Value {
    match estado {
        "Live" => json!(true),
        "Failed" => json!(false),
        _ => Value::Null,
    }
}

fn is_terminal(dep: &Value) -> bool {
    matches!(
        dep.get("state").and_then(Value::as_str),
        Some("Live" | "Stopped" | "Failed" | "Pruning")
    )
}

/// A causa da falha, tirada do `states_log`.
fn failure_reason(dep: &Value) -> Value {
    let Some(log) = dep.get("states_log").and_then(Value::as_array) else {
        return Value::Null;
    };

    log.iter()
        .rev()
        .find(|t| {
            matches!(
                t.get("to").and_then(Value::as_str),
                Some("RollingBack" | "Failed")
            ) && t.get("message").map(|m| !m.is_null()).unwrap_or(false)
        })
        .and_then(|t| t.get("message").cloned())
        .unwrap_or(Value::Null)
}

/// Tamanho do resumo da descrição no `list_services` e no `list_jobs`.
const DESCRIPTION_SUMMARY_CHARS: usize = 200;

/// Achata o snapshot no índice de serviços que um agente precisa para agir.
fn service_index(snapshot: &Value) -> Vec<Value> {
    let Some(lista) = snapshot.get("services").and_then(Value::as_array) else {
        return Vec::new();
    };

    lista
        .iter()
        .filter_map(|entrada| {
            let svc = entrada.get("service")?;
            let spec = svc.get("spec")?;

            let mut item = json!({
                "service_id": svc.get("id").cloned().unwrap_or(Value::Null),
                "name": spec.get("name").cloned().unwrap_or(Value::Null),
                "project": entrada.get("project_name").cloned().unwrap_or(Value::Null),
                "project_id": spec.get("project_id").cloned().unwrap_or(Value::Null),
                "status": status_label(svc.get("status")),
                "source": source_label(spec.get("source")),
                "port": spec.get("port").cloned().unwrap_or(Value::Null),
            });
            // Só a primeira linha: com 30 serviços descritos a listagem continua leve. O texto inteiro
            // vem no `ServiceGet`.
            if let Some(description) = spec.get("description").and_then(Value::as_str) {
                let (summary, truncated) =
                    crate::domain::description_summary(description, DESCRIPTION_SUMMARY_CHARS);
                item["description"] = json!(summary);
                if truncated {
                    item["description_truncated"] = json!(true);
                }
            }
            Some(item)
        })
        .collect()
}

/// Achata o `JobListAll` no que um agente precisa para decidir qual job rodar. Sem compose e sem
/// variáveis.
fn job_index(summaries: &Value) -> Vec<Value> {
    let Some(lista) = summaries.as_array() else {
        return Vec::new();
    };

    lista
        .iter()
        .filter_map(|entrada| {
            let job = entrada.get("job")?;
            let campo =
                |origem: &Value, nome: &str| origem.get(nome).cloned().unwrap_or(Value::Null);
            let mut item = json!({
                "job_id": campo(job, "id"),
                "name": campo(job, "name"),
                "project": campo(entrada, "project_name"),
                "project_id": campo(job, "project_id"),
                "trigger_service": campo(entrada, "trigger_service_name"),
                "enabled": campo(job, "enabled"),
                "schedule": campo(job, "recurrence"),
                "next_run_at": campo(job, "next_run_at"),
            });
            if let Some(run) = entrada.get("last_run").filter(|run| !run.is_null()) {
                item["last_run"] = json!({
                    "job_run_id": campo(run, "id"),
                    "success": campo(run, "success"),
                    "started_at": campo(run, "started_at"),
                    "finished_at": campo(run, "finished_at"),
                });
            }
            if let Some(description) = job.get("description").and_then(Value::as_str) {
                let (summary, truncated) =
                    crate::domain::description_summary(description, DESCRIPTION_SUMMARY_CHARS);
                item["description"] = json!(summary);
                if truncated {
                    item["description_truncated"] = json!(true);
                }
            }
            Some(item)
        })
        .collect()
}

/// `ServiceStatus` é externally-tagged e só `Error` tem campo — vira
/// `"Running"` ou `"Error: <causa>"`.
fn status_label(status: Option<&Value>) -> Value {
    match status {
        Some(Value::String(s)) => json!(s),
        Some(Value::Object(m)) if m.len() == 1 => {
            let (k, v) = m.iter().next().unwrap();
            match v.as_str() {
                Some(detalhe) if !detalhe.is_empty() => json!(format!("{k}: {detalhe}")),
                _ => json!(k),
            }
        }
        _ => Value::Null,
    }
}

/// `ServiceSource` achatado no que identifica a origem, sem arrastar o
/// `compose.content` inteiro (dezenas de KB) para dentro de uma listagem.
fn source_label(source: Option<&Value>) -> Value {
    match source {
        Some(Value::Object(m)) if m.len() == 1 => {
            let (kind, v) = m.iter().next().unwrap();
            match kind.as_str() {
                "Registry" => json!({
                    "kind": "Registry",
                    "image": v.get("image").cloned().unwrap_or(Value::Null),
                }),
                "Git" => json!({
                    "kind": "Git",
                    "url": v.get("url").cloned().unwrap_or(Value::Null),
                    "branch": v.get("branch").cloned().unwrap_or(Value::Null),
                    "dockerfile_path": v.get("dockerfile_path").cloned().unwrap_or(Value::Null),
                    "build_context": v.get("build_context").cloned().unwrap_or(Value::Null),
                }),
                "Archive" => json!({
                    "kind": "Archive",
                    "dockerfile_path": v.get("dockerfile_path").cloned().unwrap_or(Value::Null),
                    "original_filename": v.get("original_filename").cloned().unwrap_or(Value::Null),
                }),
                outro => json!({ "kind": outro }),
            }
        }
        Some(Value::String(s)) => json!({ "kind": s }),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `list_services` traz a primeira linha da descrição e avisa quando há mais; sem descrição, sem
    /// a chave.
    #[test]
    fn list_jobs_traz_o_resumo_e_nao_vaza_variaveis() {
        let lista = job_index(&json!([
            {"project_name": "Flow", "trigger_service_name": "api", "last_run": null,
             "job": {"id": "job_1", "name": "reset", "enabled": true, "recurrence": null,
                     "description": "Apaga o banco.\nDetalhes.", "compose": "x",
                     "env_vars": [{"key": "SENHA", "value": {"Plain": "s"}}]}}
        ]));
        assert_eq!(lista[0]["description"], "Apaga o banco.");
        assert_eq!(lista[0]["description_truncated"], true);
        assert!(lista[0].get("env_vars").is_none() && lista[0].get("compose").is_none());
        assert!(lista[0].get("last_run").is_none());
    }

    #[test]
    fn list_services_traz_o_resumo_da_descricao() {
        let snapshot = json!({"services": [
            {"project_name": "Loja", "service": {"id": "svc_1", "status": "Running", "spec": {
                "name": "worker", "project_id": "prj_1", "port": 80,
                "source": {"Registry": {"image": "w"}},
                "description": "Processa a fila de e-mails.\n\nSe cair, os e-mails esperam."}}},
            {"project_name": "Loja", "service": {"id": "svc_2", "status": "Running", "spec": {
                "name": "api", "project_id": "prj_1", "port": 80,
                "source": {"Registry": {"image": "a"}}}}}
        ]});
        let lista = service_index(&snapshot);
        assert_eq!(lista[0]["description"], "Processa a fila de e-mails.");
        assert_eq!(lista[0]["description_truncated"], true);
        assert!(lista[1].get("description").is_none());
    }

    /// Todo exemplo de comando escrito no roteiro precisa ser um `Command` de verdade.
    #[test]
    fn exemplos_do_roteiro_sao_comandos_validos() {
        let exemplos: Vec<&str> = crate::api::agent::DEPLOY_GUIDE
            .split("```json\n")
            .skip(1)
            .filter_map(|bloco| bloco.split("```").next())
            .collect();
        assert_eq!(exemplos.len(), 2);
        for exemplo in exemplos {
            serde_json::from_str::<Command>(exemplo).unwrap_or_else(|e| panic!("{e}: {exemplo}"));
        }
    }

    #[test]
    fn so_banco_fila_e_storage_contam_como_instancia_nova() {
        let criar = |kind: &str| -> Command {
            serde_json::from_value(json!({"WizardCreate":
                {"kind": kind, "id": "postgres", "project_id": "p", "name": "db"}}))
            .unwrap()
        };
        assert_eq!(
            produto_criado(&criar("database")).as_deref(),
            Some("postgres")
        );
        assert_eq!(produto_criado(&criar("template")), None);
        assert_eq!(produto_criado(&Command::JobListAll), None);
    }

    #[test]
    fn rpc_aceita_command_como_valor_ou_como_texto_json() {
        let como_valor: Command =
            serde_json::from_value(normalize_command(json!("JobListAll"))).unwrap();
        // O que um cliente MCP mandou de verdade: o nome com as aspas dentro do texto.
        let como_texto: Command =
            serde_json::from_value(normalize_command(json!("\"JobListAll\""))).unwrap();
        assert!(matches!(como_valor, Command::JobListAll));
        assert!(matches!(como_texto, Command::JobListAll));

        let objeto_em_texto: Command = serde_json::from_value(normalize_command(json!(
            "{\"ServiceGet\":{\"id\":\"svc_1\"}}"
        )))
        .unwrap();
        assert!(matches!(objeto_em_texto, Command::ServiceGet { ref id } if id == "svc_1"));

        let com_espacos: Command =
            serde_json::from_value(normalize_command(json!("  ProjectList \n"))).unwrap();
        assert!(matches!(com_espacos, Command::ProjectList));

        // Objeto continua passando intacto.
        let objeto = json!({"ServiceGet": {"id": "svc_2"}});
        assert_eq!(normalize_command(objeto.clone()), objeto);
    }

    #[test]
    fn comandos_que_devolvem_valor_de_segredo_sao_proibidos_ao_agente() {
        let proibidos = [
            Command::SecretMove {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
                op: crate::protocol::SecretMoveOp::SecretToEnv,
            },
            Command::RegistryTokenCreate {
                name: "ci".into(),
                scope: "push".into(),
            },
            Command::ServiceExport {
                service_id: "s".into(),
                include_values: true,
                project_env_keys: vec![],
            },
        ];
        for c in &proibidos {
            assert!(
                proibido_ao_agente(c).is_some(),
                "{c:?} deveria ser proibido"
            );
        }
        // O sentido seguro (env → secret) e a exportação só com nomes seguem liberados.
        let liberados = [
            Command::SecretMove {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
                op: crate::protocol::SecretMoveOp::EnvToSecret,
            },
            Command::ServiceExport {
                service_id: "s".into(),
                include_values: false,
                project_env_keys: vec![],
            },
            // O agente grava um valor que ele mesmo escolheu; nada de segredo volta para ele.
            Command::EnvValueSet {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                key: "K".into(),
                value: crate::domain::EnvVarValue::Plain("v".into()),
            },
        ];
        for c in &liberados {
            assert!(
                proibido_ao_agente(c).is_none(),
                "{c:?} deveria ser liberado"
            );
        }
    }

    #[test]
    fn revelar_secret_e_proibido_ao_agente_e_o_resto_dos_secrets_nao() {
        let reveal = Command::SecretReveal {
            project_id: "p".into(),
            service_id: None,
            job_id: None,
            name: "K".into(),
        };
        assert!(proibido_ao_agente(&reveal).is_some());
        for ok in [
            Command::SecretList {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
            },
            Command::SecretSet {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
                value: "v".into(),
            },
            Command::SecretGenerate {
                project_id: "p".into(),
                service_id: None,
                job_id: None,
                name: "K".into(),
                kind: crate::protocol::SecretKind::Password,
                length: None,
                on_exists: crate::protocol::SecretOnExists::Fail,
            },
        ] {
            assert!(proibido_ao_agente(&ok).is_none());
        }
    }

    #[test]
    fn desfecho_so_e_decidido_por_live_ou_failed() {
        assert_eq!(outcome_ok("Live"), json!(true));
        assert_eq!(outcome_ok("Failed"), json!(false));
        assert_eq!(outcome_ok("Stopped"), Value::Null);
        assert_eq!(outcome_ok("Pruning"), Value::Null);
        assert_eq!(outcome_ok("BuildingImage"), Value::Null);
    }

    #[test]
    fn causa_da_falha_vem_da_ultima_transicao_com_mensagem() {
        let dep = json!({
            "state": "Failed",
            "states_log": [
                { "to": "BuildingImage", "message": null },
                { "to": "RollingBack", "message": "docker build error: sem Dockerfile" },
                { "to": "Failed", "message": null }
            ]
        });
        assert_eq!(
            failure_reason(&dep),
            json!("docker build error: sem Dockerfile")
        );
    }

    #[test]
    fn status_externally_tagged_vira_texto() {
        assert_eq!(status_label(Some(&json!("Running"))), json!("Running"));
        assert_eq!(
            status_label(Some(&json!({ "Error": "porta ocupada" }))),
            json!("Error: porta ocupada")
        );
    }

    #[test]
    fn todas_as_ferramentas_tem_schema_de_objeto() {
        for tool in TOOLS {
            assert_eq!(
                (tool.input_schema)()["type"],
                json!("object"),
                "{}",
                tool.name
            );
        }
    }
}
