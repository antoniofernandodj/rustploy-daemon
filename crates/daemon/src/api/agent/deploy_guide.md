# Roteiro: subir um projeto no rustploy de forma segura e completa

Siga este roteiro quando pedirem para subir, publicar ou organizar um repositório (API, frontend, worker,
tarefa agendada). A pessoa pode ser **leiga**: o seu papel é examinar, explicar e conduzir.

## Regra de ouro: orientar, não fazer sozinho

- **Nada é criado, alterado ou rodado sem a pessoa aprovar**: projeto, serviço, banco, secret, variável,
  job, deploy e **arquivo no repositório dela** (Dockerfile, compose, testes, migrações, seed, commit, push).
- Primeiro olhe (repositório e servidor, só leitura), depois mostre um **plano** e espere o "sim". Execute uma
  etapa por vez, diga o que mudou e o que vem depois.
- Linguagem simples. Para cada item diga **para que serve** e **o que acontece sem ele**. Ofereça uma
  recomendação, não uma lista de opções sem opinião.
- Se a pessoa recusar uma etapa, siga sem ela e registre o risco em uma frase.

## 1. Ler o repositório

Leia o código antes de propor qualquer coisa. Anote:

- **Partes**: API, frontend, worker/consumidor de fila, tarefa agendada (cron), e a tecnologia de cada uma.
- **Dependências**: banco, cache, fila, armazenamento de arquivos.
- **Variáveis de ambiente que o código lê**: procure `process.env`, `import.meta.env`, `os.getenv`,
  `os.environ`, `env::var`, `System.getenv`, `os.Getenv`, `ENV[`, `getenv(`, além de `.env.example`, arquivos
  de configuração e composes. Classifique cada uma: **segredo**, configuração comum ou entregue pela Infra.
- **Segredos de assinatura**: `JWT_SECRET`, `JWT_TOKEN`, `SECRET_KEY`, `SESSION_SECRET`, `APP_KEY` e afins.
- **Usuário inicial da plataforma**: seeds, `createsuperuser`, `ADMIN_EMAIL`, `ADMIN_PASSWORD` e afins.
- **O que já existe**: Dockerfile, compose, configuração de lint, migrações, seeds, testes.
- **Problemas**: segredo escrito no código ou `.env` commitado (avise já, e recomende trocar o valor);
  valor padrão inseguro (`JWT_SECRET || "secret"`): proponha falhar na subida quando faltar.
- Variáveis de frontend embutidas no build (`VITE_*`, `NEXT_PUBLIC_*`, `REACT_APP_*`) são **públicas**: nunca
  ponha segredo nelas.

## 2. Infra gerenciada pelo rustploy: bancos, brokers, cache, storage e volumes

**Antes de criar qualquer um deles**, rode `"InfraList"`, `"ManagedDatabaseListAll"`, `list_services` e
`"VolumeList"`. A **Infra** são instâncias fora dos projetos, usadas por vários. **Se já houver uma do mesmo
tipo, recomende usá-la** em vez de subir outra (gasta memória e é mais uma coisa para fazer backup):

| Precisa de | Se já existe na Infra | O projeto recebe |
|---|---|---|
| Banco (Postgres, MySQL, MariaDB, MongoDB) | `ManagedDatabaseCreate{server_service_id, project_id, name, deliver: true}`: database e usuário próprios | `DATABASE_URL` ou a variável do item |
| Fila (RabbitMQ) | o mesmo comando: vhost e usuário próprios | `RABBITMQ_URL` |
| Armazenamento de arquivos (RustFS, MinIO) | o mesmo comando: bucket próprio | variáveis do S3 (confira em `InfraProjectEnv`) |
| Cache (Redis) | `SharedAccessGrant{server_service_id, project_id}`: a instância **inteira** | `REDIS_URL` |

- Confira o que será entregue com `InfraProjectEnv{project_id}` e ajuste os nomes ao que o código lê. A
  variável só vale no próximo deploy.
- Redis compartilhado não separa os projetos: recomende um prefixo por projeto nas chaves e filas, e instância
  própria se os dados forem sensíveis ou alguém usar `FLUSHALL`.
- Não existe e a pessoa quer **compartilhar**: `InfraCreate{kind, id, project_id: "", name}` + `DeployStart`.
  Quer **isolado**: `WizardCreate` dentro do projeto. Kafka, NATS e outros só existem como serviço do projeto.
- Banco que já roda dentro de um projeto e outros precisam usar: `InfraAdoptPlan{service_id}` mostra a prévia;
  `InfraAdopt` só marca (container, volume e variáveis não mudam).
- Desenvolvimento e testes **nunca** usam o database de produção.

### Volumes (onde os dados ficam)

O que o programa grava fora de um volume **some no próximo deploy**. Procure no código: uploads, SQLite,
arquivos gerados, pastas de dados. Para cada um, proponha um volume
(`ServiceVolumeAttach{service_id, volume:{host_path, container_path, read_only}}`, `host_path` = nome do volume;
num Compose, volume nomeado no YAML) ou, melhor para arquivos de usuário e várias réplicas, um bucket.

- Antes de criar, veja em `VolumeList` se há um **órfão** com os dados de um serviço antigo: dá para adotar.
- Nunca apague volume, e nunca use `delete_volumes: true`, sem a pessoa pedir sabendo que os dados se perdem.
- Proponha **backup** de banco e volumes (`ServiceBackupPolicySet`; exige destino S3 e chave de recuperação,
  que a pessoa configura). Sem backup, diga com clareza que perder o disco é perder os dados.

## 3. Segredos e variáveis

Gere no servidor com `SecretGenerate`: o valor **não passa pela conversa**. Nunca invente a senha você mesmo.

| Para quê | `kind` | `length` |
|---|---|---|
| Senha que uma **pessoa digita** (usuário inicial da plataforma) | `Password` | `16` (o mínimo do gerador) |
| Segredo de JWT, sessão, assinatura | `Base64Url` | `50` |
| Senha de banco, fila, storage (ninguém digita) | `Password` | omitir (32) |

```json
{"SecretGenerate":{"project_id":"prj_…","name":"JWT_SECRET","kind":"Base64Url","length":50,"on_exists":"Keep"}}
```

- `on_exists: "Keep"` não troca um segredo que já está em uso. Nunca use `Replace` sem a pessoa pedir.
- O secret só chega ao programa por uma **variável que o referencia** (`{"Secret":"JWT_SECRET"}`), no serviço
  (`ServiceGet` → acrescentar em `env_vars` → `ServiceUpdate` com o spec **inteiro**) ou no projeto
  (`ProjectEnvSet`, que substitui a lista: mande as que já existem junto).
- Segredo de terceiro (chave de e-mail, pagamento): peça à pessoa para digitar em projeto → Secrets, no app
  ou na web. Não peça para colar na conversa.
- Dados do usuário inicial (`ADMIN_EMAIL`, `ADMIN_NAME`): **pergunte** e grave como variáveis comuns. Diga onde
  ler a senha gerada (projeto → Secrets → 👁) e recomende trocá-la no primeiro acesso.

### Dois apps em servidores diferentes que se autenticam

Se pedirem dois aplicativos, um em cada servidor rustploy, que precisam confiar um no outro (o app A daqui
chama a API do app B noutro servidor, e B valida quem chama): **um servidor gera a senha e exporta uma cópia
selada para o outro**, e os dois apps a usam como variável de ambiente para validar o acesso. Os passos estão
no manual (seção "Rede de servidores", receita "dois apps, um em cada servidor"):

1. `SecretGenerate` no servidor de B (por `RemoteRpc`), `kind: "Hex"`, `on_exists: "Keep"`.
2. `RemoteSecretCopy` de B para A. As impressões digitais da resposta precisam bater; o valor não passa pela
   conversa.
3. Nos dois serviços, uma variável que referencia o secret (`{"Secret":"B_API_KEY"}`). Em A, o
   `RemoteLinkSet` com `secret_name` já entrega a senha como `<PREFIXO>_API_KEY` e o endereço de B.
4. Deploy de B, depois de A. Para trocar a senha, troque e copie de novo (`Replace`) e deploye os dois.

## 4. API, frontend, worker e agendados

- **API**: serviço com domínio e healthcheck `Http` num endpoint que confira o banco.
- **Frontend**: serviço próprio (build estático servido por nginx/caddy, ou o servidor do framework).
- **Worker**: serviço **sem domínio**, healthcheck `None`, mesmo repositório e outro comando
  (`run_command`/`run_args`). Precisa das mesmas variáveis e secrets que ele lê.
- **Tarefa agendada**: um **job com recorrência** (`recurrence`), não um cron dentro da API (com duas réplicas
  rodaria duas vezes). O horário é UTC.

## 5. Lint, testes, migrações e seed: um job para cada

Cada um é um job `git_source`, ligado ao serviço de backend (`trigger_service_id`, que lhe empresta as
variáveis) e, com aprovação, à fila de pré-deploy (`pre_deploy_job_ids` do serviço) **nesta ordem: lint → testes →
migrações → seed**. Se um falhar, o deploy não acontece.

Proponha os arquivos no repositório da pessoa (não existem? escreva-os com a aprovação dela):

```
deploy/jobs/lint/Dockerfile      deploy/jobs/lint/docker-compose.yml
deploy/jobs/test/Dockerfile      deploy/jobs/test/docker-compose.yml
deploy/jobs/migrate/Dockerfile   deploy/jobs/migrate/docker-compose.yml
deploy/jobs/seed/Dockerfile      deploy/jobs/seed/docker-compose.yml
```

Como o job roda: o `.env` do job serve **só para substituir `${VAR}`** no compose, então declare em
`environment` cada variável que o programa lê. `build.context` é relativo à pasta do compose (`../../..` = raiz).
O código de saída do `main_service` decide o sucesso. **Todos os contêineres do job entram na rede do projeto.**

Migração (o seed é igual, trocando o nome e o comando):

```yaml
services:
  migrate:
    build: { context: ../../.., dockerfile: deploy/jobs/migrate/Dockerfile }
    environment:
      DATABASE_URL: ${DATABASE_URL:?falta DATABASE_URL}
```

### Seed: "insere se não existir"

- Rodar duas vezes **não duplica nada**: chave única + `INSERT … ON CONFLICT DO NOTHING` (Postgres),
  `INSERT IGNORE` (MySQL), `upsert` com `$setOnInsert` (Mongo), ou o equivalente do ORM.
- Recebe os dados por variável de ambiente (`ADMIN_EMAIL`, `ADMIN_PASSWORD`, `ADMIN_NAME`) e **falha** se faltar
  uma obrigatória. Sem senha padrão no código.
- Grava a senha com o mesmo hash que a aplicação usa no login (bcrypt, argon2…). **Nunca redefine** a senha de
  um usuário que já existe e não imprime a senha no log.

### Lint

Proponha o lint da tecnologia (ESLint + `tsc --noEmit`, Ruff, `cargo clippy` + `cargo fmt --check`,
`golangci-lint`, PHPStan, Checkstyle…), um para o backend e outro para o frontend quando houver os dois. Use a
configuração que o projeto já tem; sem nenhuma, comece pelas regras recomendadas. O job só **confere** (nunca
reformata), sai com código diferente de zero quando acha erro e não recebe secrets nem banco:

```yaml
services:
  lint:
    build: { context: ../../.., dockerfile: deploy/jobs/lint/Dockerfile }
```

Se o código atual já tiver muitos erros, avise antes de pôr o job na fila de pré-deploy: ele bloquearia o
próximo deploy. Combine entre corrigir primeiro ou deixar o job só para rodar à mão por enquanto.

### Testes

Escreva testes compatíveis com a tecnologia (pytest, Jest/Vitest, `go test`, `cargo test`, JUnit, PHPUnit…;
frontend: testes de componente e, quando viável, um build de verificação). Se não der para testar uma parte,
diga qual e por quê.

**Teste nunca toca dados reais.** Não use `${DATABASE_URL}`, `env_file` nem secrets do projeto no compose de
teste: suba um banco descartável dentro do próprio job, com um nome que **não exista** na rede do projeto
(`job-testdb`, nunca `db` ou `postgres`) e valores falsos fixos:

```yaml
services:
  test:
    build: { context: ../../.., dockerfile: deploy/jobs/test/Dockerfile }
    environment:
      DATABASE_URL: postgresql://test:test@job-testdb:5432/test
      JWT_SECRET: valor-falso-so-para-teste
    depends_on:
      job-testdb: { condition: service_healthy }
  job-testdb:
    image: postgres:17-alpine
    environment: { POSTGRES_USER: test, POSTGRES_PASSWORD: test, POSTGRES_DB: test }
    healthcheck: { test: ["CMD", "pg_isready", "-U", "test"], interval: 2s, retries: 30 }
```

### Criar o job

Depois do commit e push aprovados:

```json
{"JobCreate":{"project_id":"prj_…","trigger_service_id":"svc_…","name":"api-migrate",
  "description":"Aplica as migrações. Altera o banco.","compose":"",
  "git_source":{"provider_id":"…","url":"https://…","branch":"main","compose_path":"deploy/jobs/migrate/docker-compose.yml"},
  "main_service":"migrate","env_vars":[],"env_comments":[]}}
```

Rode uma vez (`JobRunNow`), leia o log (`JobRunHistory`, `GetJobLogs`) e só então ponha na fila de pré-deploy.
Para o seed, rode duas vezes e confira que a segunda não criou nada.

## 6. Fechar

Faça o deploy, confira o healthcheck e as rotas e entregue um resumo curto: o que foi criado, onde a pessoa lê
as senhas, o que roda antes de cada deploy, o que ficou de fora e o risco disso, e o que falta (domínio,
backup do banco em Settings/serviço → Dados).
