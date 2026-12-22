//! `rustploy-cli repos check|fix`: troca a referência dos repositórios em uso, de nome para ID.
//!
//! Fala com o daemon pela API, com ele no ar: a infra em disco é dele, e escrever nela por fora
//! correria contra a gravação do próprio daemon.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// O daemon consulta o provedor uma vez por repositório.
const TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Default, Debug, PartialEq)]
struct Opts {
    server: Option<String>,
    config: Option<PathBuf>,
    yes: bool,
    only: Vec<String>,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut opts = Opts::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| anyhow!("{name} precisa de um valor"))
        };
        match flag {
            "--server" => opts.server = Some(value("--server")?),
            "-c" | "--config" => opts.config = Some(value("--config")?.into()),
            "-y" | "--yes" => opts.yes = true,
            // Na linha de comando ela ficaria no histórico do shell e no `ps`.
            "--token" => bail!("passe a chave da API pela variável RUSTPLOY_TOKEN"),
            f if f.starts_with('-') => bail!("opção desconhecida: {f}"),
            _ => opts.only.push(arg.clone()),
        }
    }
    Ok(opts)
}

struct Target {
    server: String,
    token: Option<String>,
}

/// Endereço e chave a partir do `[api]` do config.toml. Com chave mestra configurada, a `token` é só de
/// visitante e não pode gravar: usa a mestra.
fn target_from_config(text: &str) -> Result<Target> {
    let doc: toml::Value = toml::from_str(text).context("config.toml inválido")?;
    let api = doc.get("api");
    let get = |key: &str| {
        api.and_then(|a| a.get(key))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let port = api
        .and_then(|a| a.get("port"))
        .and_then(|v| v.as_integer())
        .unwrap_or(9797);
    let server = match (get("domain"), get("bind_address")) {
        (Some(domain), _) => format!("https://{domain}:{port}"),
        (None, None | Some("0.0.0.0" | "::" | "[::]")) => format!("http://127.0.0.1:{port}"),
        (None, Some(address)) if address.contains(':') && !address.starts_with('[') => {
            format!("http://[{address}]:{port}")
        }
        (None, Some(address)) => format!("http://{address}:{port}"),
    };
    Ok(Target {
        server,
        token: get("master_token").or(get("token")).map(String::from),
    })
}

fn target(opts: &Opts) -> Result<Target> {
    let env_token = std::env::var("RUSTPLOY_TOKEN")
        .ok()
        .filter(|t| !t.is_empty());
    if let Some(server) = &opts.server {
        // A chave do config.toml é deste servidor: nunca vai para um endereço passado à mão.
        return Ok(Target {
            server: server.trim_end_matches('/').to_string(),
            token: env_token,
        });
    }
    let path = opts
        .config
        .clone()
        .or_else(|| std::env::var_os("RUSTPLOY_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| super::DEFAULT_CONFIG.into());
    let mut target = target_from_config(&read(&path)?)?;
    if env_token.is_some() {
        target.token = env_token;
    }
    Ok(target)
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| {
        format!(
            "não consegui ler {} (só o dono lê: rode com sudo, ou passe --server e RUSTPLOY_TOKEN)",
            path.display()
        )
    })
}

async fn rpc(target: &Target, command: Value) -> Result<Value> {
    let client = reqwest::Client::builder().timeout(TIMEOUT).build()?;
    let mut request = client
        .post(format!("{}/api/rpc", target.server))
        .json(&command);
    if let Some(token) = &target.token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("sem conexão com o daemon em {}", target.server))?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        if status.as_u16() == 400 && body.contains("unknown variant") {
            bail!("este daemon ainda não referencia repositórios por ID: atualize-o primeiro");
        }
        bail!("o daemon respondeu HTTP {status}: {body}");
    }
    let value: Value = serde_json::from_str(&body).context("resposta do daemon ilegível")?;
    if let Some(error) = value.get("Err") {
        bail!("{}", text(error, "message"));
    }
    Ok(value)
}

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn render(rows: &[Value]) -> String {
    let mut out = String::new();
    for (status, title) in [
        ("Ready", "SÓ POR URL (o `repos fix` grava o ID)"),
        ("Renamed", "RENOMEADO (o `repos fix` atualiza a URL)"),
        ("Pinned", "JÁ POR ID"),
        ("NotFound", "NÃO ENCONTRADO NO PROVEDOR (continua por URL)"),
        ("Unavailable", "NÃO DEU PARA CONFERIR (continua como está)"),
        ("UrlOnly", "SEM SUPORTE A ID (continua por URL)"),
    ] {
        let group: Vec<_> = rows
            .iter()
            .filter(|r| text(r, "status") == status)
            .collect();
        if group.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{title}: {}\n", group.len()));
        for row in group {
            let kind = if row["is_job"] == json!(true) {
                "job"
            } else {
                "serviço"
            };
            out.push_str(&format!(
                "  {} [{kind} {}]\n    {}\n",
                text(row, "name"),
                text(row, "id"),
                text(row, "url")
            ));
            if !text(row, "full_name").is_empty() {
                out.push_str(&format!(
                    "    → {} (ID {})\n",
                    text(row, "full_name"),
                    text(row, "repo_id")
                ));
            }
            if !text(row, "detail").is_empty() {
                out.push_str(&format!("    {}\n", text(row, "detail")));
            }
        }
    }
    if out.is_empty() {
        out.push_str("\nNenhum serviço ou job usa um repositório Git.\n");
    }
    out
}

/// O que gravar: o ID de quem está só por URL e o nome de quem foi renomeado, limitados a `only` se houver.
fn pins(rows: &[Value], only: &[String]) -> Result<Vec<Value>> {
    if let Some(unknown) = only
        .iter()
        .find(|id| !rows.iter().any(|r| text(r, "id") == id.as_str()))
    {
        bail!("nenhum serviço ou job com repositório Git tem o ID {unknown}");
    }
    Ok(rows
        .iter()
        .filter(|r| matches!(text(r, "status"), "Ready" | "Renamed"))
        .filter(|r| only.is_empty() || only.iter().any(|id| id == text(r, "id")))
        .map(|r| json!({"id": r["id"], "is_job": r["is_job"], "repo_id": r["repo_id"]}))
        .collect())
}

/// Aviso final quando o provedor não respondeu por alguma referência: sem ele, "nada a gravar" pareceria "tudo pronto".
fn unchecked_warning(rows: &[Value], only: &[String]) -> Option<String> {
    let count = rows
        .iter()
        .filter(|r| text(r, "status") == "Unavailable")
        .filter(|r| only.is_empty() || only.iter().any(|id| id == text(r, "id")))
        .count();
    (count > 0).then(|| {
        format!(
            "{count} referência(s) não puderam ser conferidas (motivo acima) e continuam como estavam. \
             Repita o `repos fix` antes de renomear esses repositórios."
        )
    })
}

fn confirm(count: usize) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("sem terminal para confirmar: confira com `repos check` e repita com --yes");
    }
    eprint!(
        "Cada serviço acima aponta para o repositório certo? Gravar {count} referência(s)? [s/N] "
    );
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "s" | "sim" | "y" | "yes"
    ))
}

pub fn run(args: &[String]) -> Result<String> {
    let fix = match args.first().map(String::as_str) {
        Some("check") => false,
        Some("fix") => true,
        _ => bail!("use `repos check` ou `repos fix`"),
    };
    let opts = parse(&args[1..])?;
    if !fix && (opts.yes || !opts.only.is_empty()) {
        bail!("`repos check` não recebe IDs nem --yes");
    }
    let target = target(&opts)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(execute(&target, &opts, fix))
}

async fn execute(target: &Target, opts: &Opts, fix: bool) -> Result<String> {
    eprintln!("Consultando {}…", target.server);
    let listed = rpc(target, json!("GitRepoRefList")).await?;
    let rows = listed["GitRepoRefs"]
        .as_array()
        .ok_or_else(|| anyhow!("resposta inesperada do daemon"))?;
    let report = render(rows);
    if !fix {
        return Ok(report.trim().to_string());
    }
    println!("{}", report.trim());
    let pins = pins(rows, &opts.only)?;
    let unchecked = unchecked_warning(rows, &opts.only);
    if pins.is_empty() {
        if let Some(warning) = unchecked {
            bail!("nada foi gravado: {warning}");
        }
        return Ok("\nNada a gravar.".into());
    }
    println!();
    if !opts.yes && !confirm(pins.len())? {
        return Ok("Nada foi gravado.".into());
    }
    let done = rpc(target, json!({"GitRepoRefPin": {"pins": pins}})).await?;
    let results = done["GitRepoPins"]
        .as_array()
        .ok_or_else(|| anyhow!("resposta inesperada do daemon"))?;
    let failures: Vec<String> = results
        .iter()
        .filter(|r| !r["error"].is_null())
        .map(|r| format!("  {}: {}", text(r, "id"), text(r, "error")))
        .collect();
    let saved = results.len() - failures.len();
    if failures.is_empty() {
        if let Some(warning) = unchecked {
            bail!("{saved} referência(s) gravada(s), mas {warning}");
        }
        return Ok(format!("{saved} referência(s) gravada(s)."));
    }
    bail!(
        "{saved} gravada(s), {} não:\n{}",
        failures.len(),
        failures.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn endereco_e_chave_vem_do_config() {
        let t = target_from_config("").unwrap();
        assert_eq!(
            (t.server.as_str(), t.token),
            ("http://127.0.0.1:9797", None)
        );
        let t = target_from_config(
            "[api]\nbind_address='0.0.0.0'\nport=9000\ntoken='v'\nmaster_token='m'",
        )
        .unwrap();
        assert_eq!(t.server, "http://127.0.0.1:9000");
        assert_eq!(t.token.as_deref(), Some("m"));
        let t = target_from_config("[api]\ndomain='r.exemplo.com'\ntoken='v'").unwrap();
        assert_eq!(t.server, "https://r.exemplo.com:9797");
        assert_eq!(t.token.as_deref(), Some("v"));
    }

    #[test]
    fn opcoes_e_token_recusado_na_linha_de_comando() {
        let o = parse(&args(&["s1", "--yes", "--server=http://x:1", "j1"])).unwrap();
        assert_eq!(o.only, args(&["s1", "j1"]));
        assert!(o.yes);
        assert_eq!(o.server.as_deref(), Some("http://x:1"));
        assert!(parse(&args(&["--token", "x"])).is_err());
        assert!(run(&args(&["check", "--yes"])).is_err());
    }

    #[test]
    fn avisa_quando_o_provedor_nao_respondeu() {
        let rows = vec![
            json!({"id":"s1","status":"Unavailable"}),
            json!({"id":"s2","status":"Pinned"}),
        ];
        assert!(unchecked_warning(&rows, &[]).unwrap().starts_with("1 "));
        assert!(unchecked_warning(&rows, &args(&["s2"])).is_none());
        assert!(unchecked_warning(&rows[1..], &[]).is_none());
    }

    #[test]
    fn grava_so_o_que_esta_por_url_e_foi_pedido() {
        let rows = vec![
            json!({"id":"s1","is_job":false,"name":"p/api","url":"u1","status":"Ready","repo_id":"7","full_name":"o/a"}),
            json!({"id":"s2","is_job":false,"name":"p/ui","url":"u2","status":"Pinned","repo_id":"8","full_name":"o/b"}),
            json!({"id":"j1","is_job":true,"name":"p/bkp","url":"u3","status":"Ready","repo_id":"9","full_name":"o/c"}),
            json!({"id":"s3","is_job":false,"name":"p/x","url":"u4","status":"UrlOnly","repo_id":null}),
            json!({"id":"s4","is_job":false,"name":"p/r","url":"u5","status":"Renamed","repo_id":"5","full_name":"o/n"}),
        ];
        assert_eq!(pins(&rows, &[]).unwrap().len(), 3);
        assert_eq!(
            pins(&rows, &args(&["j1"])).unwrap(),
            vec![json!({"id":"j1","is_job":true,"repo_id":"9"})]
        );
        assert!(pins(&rows, &args(&["nao_existe"])).is_err());
        let report = render(&rows);
        assert!(report.contains("→ o/a (ID 7)"), "{report}");
        assert!(report.contains("[job j1]"), "{report}");
    }
}
