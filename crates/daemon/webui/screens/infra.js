// screens/infra.js — seção "Infra": bancos, brokers e armazenamentos que o servidor
// oferece aos projetos. Porta de handlers/infra.luau. Ver docs/plano-infra-gerenciada.md.
import { t } from "../i18n.js";
import { serviceCardView } from "./project_detail.js";

const CATEGORIES = [
  { id: "Database", label: "Bancos" },
  { id: "Broker", label: "Brokers e cache" },
  { id: "Storage", label: "Armazenamento" },
];

const projectsOf = (store) => (store.snap && store.snap.projects) || [];

document.addEventListener("alpine:init", () => {
  Alpine.data("infraScreen", () => ({
    get store() {
      return Alpine.store("app");
    },
    items: [],
    adopt: null, // { serviceId, plan } enquanto "Adotar" está aberto
    descriptionOpenId: null,

    init() {
      this.$watch(() => this.store.view, (view) => {
        if (view === "infra") this.load();
      });
      if (this.store.view === "infra") this.load();
    },

    async load() {
      const listResponse = await this.store.api.rpc("InfraList");
      this.items = (listResponse.ok && listResponse.value?.Infra) || [];
    },

    /** Só as categorias que têm item. */
    get groups() {
      const services = (this.store.snap && this.store.snap.services) || [];
      return CATEGORIES.map((category) => ({
        ...category,
        cards: this.items
          .filter((item) => item.category === category.id)
          .map((item) => services.find((entry) => entry.service.id === item.service_id))
          .filter(Boolean)
          .map((entry) => serviceCardView(this.store, entry)),
      })).filter((group) => group.cards.length);
    },
    canDeleteItem(serviceId) {
      const item = this.items.find((candidate) => candidate.service_id === serviceId);
      return !item || Object.keys(item.running_by_project || {}).length === 0;
    },
    async removeItem(serviceId) {
      await this.store.stopAndDeleteService(serviceId);
      await this.load();
    },

    /** Serviços que podem ser adotados: Compose de um produto de infra, ainda fora dela. */
    get candidates() {
      const products = ["postgres", "postgresql", "mysql", "mariadb", "mongodb", "mongo", "rabbitmq", "redis", "rustfs", "minio"];
      return ((this.store.snap && this.store.snap.services) || [])
        .filter((pair) => pair.service.spec.source?.Compose && pair.service.spec.shared && !pair.service.spec.shared.infra
          && products.includes((pair.service.spec.product || "").toLowerCase()))
        .map((pair) => ({ id: pair.service.id, label: pair.service.spec.name + " (" + (pair.project_name || "") + ")" }));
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
  }));

  /** Aba "Acessos" da tela de serviço de um item da Infra. */
  Alpine.data("infraAccess", () => ({
    get store() {
      return Alpine.store("app");
    },
    item: null,
    projectId: "",
    name: "",

    init() {
      this.load();
    },
    async load() {
      const listResponse = await this.store.api.rpc("InfraList");
      const items = (listResponse.ok && listResponse.value?.Infra) || [];
      this.item = items.find((item) => item.service_id === this.store.selectedServiceId) || null;
    },
    get projects() {
      return projectsOf(this.store).filter((project) => !project.infra_host);
    },
    projectName(projectId) {
      const found = projectsOf(this.store).find((project) => project.id === projectId);
      return found ? found.name : projectId;
    },
    get resourceLabel() {
      return { Database: t("database"), Vhost: "vhost", Bucket: "bucket", Instance: "" }[this.item?.resource_kind];
    },
    /** Recursos entregues e, sem recurso listado (Redis, ou só rede), os acessos. */
    get rows() {
      if (!this.item) return [];
      const running = this.item.running_by_project || {};
      const lockedBy = (projectId) => (running[projectId] ? t`em uso por: ${running[projectId].join(", ")}` : "");
      const resources = this.item.resources.map((resource) => ({
        key: resource.id,
        title: resource.name,
        detail: this.projectName(resource.project_id) + " · " + resource.env_var,
        projectId: resource.project_id,
        resource,
        lockedBy: lockedBy(resource.project_id),
      }));
      const accessOnly = this.item.project_ids
        .filter((projectId) => !this.item.resources.some((resource) => resource.project_id === projectId))
        .map((projectId) => ({ key: projectId, title: this.projectName(projectId), detail: "", projectId, resource: null, lockedBy: lockedBy(projectId) }));
      return resources.concat(accessOnly);
    },

    async grant() {
      const item = this.item;
      if (!this.projectId || (item.resource_kind !== "Instance" && !this.name.trim())) {
        this.store.toastError(t("Escolha o projeto e o nome."));
        return;
      }
      const command = item.resource_kind === "Instance"
        ? { SharedAccessGrant: { server_service_id: item.service_id, project_id: this.projectId } }
        : { ManagedDatabaseCreate: { server_service_id: item.service_id, project_id: this.projectId, name: this.name.trim(), deliver: true } };
      const grantResponse = await this.store.api.rpcChecked(command);
      this.store.toastResult(grantResponse, t("acesso criado; vale no próximo deploy do projeto"));
      if (grantResponse.ok) {
        this.name = "";
        await this.load();
      }
    },
    async removeResource(resource) {
      const warning = this.item.resource_kind === "Bucket"
        ? t("O projeto deixa de receber a variável. O bucket e os arquivos continuam no armazenamento.")
        : t("Os dados dele são apagados, sem volta.");
      if (!confirm(t`Apagar ${resource.name}?` + "\n\n" + warning)) return;
      const removeResponse = await this.store.api.rpcChecked({ ManagedDatabaseDelete: { id: resource.id } });
      this.store.toastResult(removeResponse, t`${resource.name} removido`);
      if (removeResponse.ok) await this.load();
    },
    async revoke(projectId) {
      if (!confirm(t`Revogar o acesso de ${this.projectName(projectId)}?` + "\n\n" + t("Os serviços do projeto deixam de alcançar este item."))) return;
      const revokeResponse = await this.store.api.rpcChecked({ SharedAccessRevoke: { server_service_id: this.item.service_id, project_id: projectId } });
      this.store.toastResult(revokeResponse, t("acesso revogado"));
      if (revokeResponse.ok) await this.load();
    },
    async release() {
      const item = this.item;
      if (!confirm(t`Tirar ${item.name} da Infra?` + "\n\n" + t("Ele volta a ser um serviço do projeto. Dados e acessos não mudam."))) return;
      const releaseResponse = await this.store.api.rpcChecked({ InfraRelease: { service_id: item.service_id } });
      this.store.toastResult(releaseResponse, t("item devolvido ao projeto"));
      if (!releaseResponse.ok) return;
      await this.store.refreshNow();
      this.store.nav("infra");
    },
  }));
});
