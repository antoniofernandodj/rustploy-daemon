// screens/infra.js — seção "Infra": bancos, brokers e armazenamentos que o servidor
// oferece aos projetos. Porta de handlers/infra.luau. Ver docs/plano-infra-gerenciada.md.
import { t } from "../i18n.js";

const CATEGORIES = [
  { id: "Database", kind: "database", label: "Bancos" },
  { id: "Broker", kind: "broker", label: "Brokers e cache" },
  { id: "Storage", kind: "storage", label: "Armazenamento" },
];

document.addEventListener("alpine:init", () => {
  Alpine.data("infraScreen", () => ({
    get store() {
      return Alpine.store("app");
    },
    items: [],
    catalog: { dbs: [], brokers: [], storages: [] },
    draft: null, // { category, engine, name } enquanto "Novo" está aberto
    adopt: null, // { serviceId, plan } enquanto "Adotar" está aberto
    forms: {}, // service_id -> { name, projectId }

    init() {
      this.$watch(() => this.store.view, (view) => {
        if (view === "infra") this.load();
      });
      if (this.store.view === "infra") this.load();
    },

    async load() {
      const listResponse = await this.store.api.rpc("InfraList");
      this.items = (listResponse.ok && listResponse.value?.Infra) || [];
      for (const item of this.items) this.forms[item.service_id] ||= { name: "", projectId: "" };
    },

    get projects() {
      return ((this.store.snap && this.store.snap.projects) || []).filter((project) => !project.infra_host);
    },
    projectName(projectId) {
      const found = ((this.store.snap && this.store.snap.projects) || []).find((project) => project.id === projectId);
      return found ? found.name : projectId;
    },
    get groups() {
      return CATEGORIES.map((category) => ({
        ...category,
        items: this.items.filter((item) => item.category === category.id),
      }));
    },
    resourceLabel(item) {
      return { Database: t("database"), Vhost: "vhost", Bucket: "bucket", Instance: "" }[item.resource_kind];
    },
    /** Projetos com acesso à instância que não têm recurso listado (Redis, ou só rede). */
    accessOnly(item) {
      return item.project_ids.filter((id) => !item.resources.some((resource) => resource.project_id === id));
    },

    /** Serviços que podem ser adotados: Compose de um produto de infra, ainda fora dela. */
    get candidates() {
      const products = ["postgres", "postgresql", "mysql", "mariadb", "mongodb", "mongo", "rabbitmq", "redis", "rustfs", "minio"];
      return ((this.store.snap && this.store.snap.services) || [])
        .filter((pair) => pair.service.spec.source?.Compose && pair.service.spec.shared && !pair.service.spec.shared.infra
          && products.includes((pair.service.spec.product || "").toLowerCase()))
        .map((pair) => ({ id: pair.service.id, label: pair.service.spec.name + " (" + (pair.project_name || "") + ")" }));
    },

    async openNew() {
      this.catalog = await this.store.fetchWizardCatalog("");
      this.draft = { category: "database", engine: "", name: "" };
    },
    get engines() {
      if (!this.draft) return [];
      return { database: this.catalog.dbs, broker: this.catalog.brokers, storage: this.catalog.storages }[this.draft.category] || [];
    },
    async create() {
      const draft = this.draft;
      if (!draft.engine || !draft.name.trim()) {
        this.store.toastError(t("Escolha o motor e o nome."));
        return;
      }
      const createResponse = await this.store.api.rpcChecked({
        InfraCreate: { kind: draft.category, id: draft.engine, project_id: "", name: draft.name.trim() },
      });
      this.store.toastResult(createResponse, t("item criado; fazendo o deploy"));
      const created = createResponse.ok && createResponse.value?.Service;
      if (!created) return;
      this.draft = null;
      await this.store.api.rpcChecked({ DeployStart: { service_id: created.id, spec_override: null } });
      await this.store.refreshNow();
      await this.load();
    },

    async planAdopt(serviceId) {
      if (!serviceId) return;
      const planResponse = await this.store.api.rpcChecked({ InfraAdoptPlan: { service_id: serviceId } });
      if (planResponse.ok) this.adopt = { serviceId, plan: planResponse.value.InfraAdoptPlan };
      else this.store.toastResult(planResponse, "");
    },
    async confirmAdopt() {
      const adoptResponse = await this.store.api.rpcChecked({ InfraAdopt: { service_id: this.adopt.serviceId } });
      this.store.toastResult(adoptResponse, t("item movido para a Infra"));
      if (!adoptResponse.ok) return;
      this.adopt = null;
      await this.store.refreshNow();
      await this.load();
    },
    async release(item) {
      if (!confirm(t`Tirar ${item.name} da Infra?` + "\n\n" + t("Ele volta a ser um serviço do projeto. Dados e acessos não mudam."))) return;
      const releaseResponse = await this.store.api.rpcChecked({ InfraRelease: { service_id: item.service_id } });
      this.store.toastResult(releaseResponse, t("item devolvido ao projeto"));
      if (!releaseResponse.ok) return;
      await this.store.refreshNow();
      await this.load();
    },

    async addResource(item) {
      const form = this.forms[item.service_id];
      if (!form.projectId || (item.resource_kind !== "Instance" && !form.name.trim())) {
        this.store.toastError(t("Escolha o projeto e o nome."));
        return;
      }
      const command = item.resource_kind === "Instance"
        ? { SharedAccessGrant: { server_service_id: item.service_id, project_id: form.projectId } }
        : { ManagedDatabaseCreate: { server_service_id: item.service_id, project_id: form.projectId, name: form.name.trim(), deliver: true } };
      const addResponse = await this.store.api.rpcChecked(command);
      this.store.toastResult(addResponse, t("acesso criado; vale no próximo deploy do projeto"));
      if (addResponse.ok) {
        form.name = "";
        await this.load();
      }
    },
    async removeResource(item, resource) {
      const warning = item.resource_kind === "Bucket"
        ? t("O projeto deixa de receber a variável. O bucket e os arquivos continuam no armazenamento.")
        : t("Os dados dele são apagados, sem volta.");
      if (!confirm(t`Apagar ${resource.name}?` + "\n\n" + warning)) return;
      const removeResponse = await this.store.api.rpcChecked({ ManagedDatabaseDelete: { id: resource.id } });
      this.store.toastResult(removeResponse, t`${resource.name} removido`);
      if (removeResponse.ok) await this.load();
    },
    async revoke(item, projectId) {
      if (!confirm(t`Revogar o acesso de ${this.projectName(projectId)}?` + "\n\n" + t("Os serviços do projeto deixam de alcançar este item."))) return;
      const revokeResponse = await this.store.api.rpcChecked({ SharedAccessRevoke: { server_service_id: item.service_id, project_id: projectId } });
      this.store.toastResult(revokeResponse, t("acesso revogado"));
      if (revokeResponse.ok) await this.load();
    },
  }));
});
