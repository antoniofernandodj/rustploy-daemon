// screens/dependencies.js — o mapa de quem depende de quem entre os projetos (na GUI, o mini-app
// "Dependências"). O grafo vem do daemon (`DependencyGraph`); as posições, de
// ../dependency_layout.js. As linhas são um SVG atrás dos cartões, que são botões de verdade.
import { layoutDependencies, linkPath } from "../dependency_layout.js";
import { t } from "../i18n.js";

document.addEventListener("alpine:init", () => {
  Alpine.data("dependencies", () => ({
    graph: null,
    selected: "",
    problem: "",
    isLoading: false,

    get store() {
      return Alpine.store("app");
    },

    init() {
      this.$watch("store.view", (view) => {
        if (view === "dependencies") this.load();
      });
    },

    async load() {
      this.isLoading = true;
      const response = await this.store.api.rpcChecked("DependencyGraph");
      this.isLoading = false;
      if (!response.ok || !response.value?.DependencyGraph) {
        const problem = String(response.error || t("resposta inesperada do daemon"));
        // Um daemon anterior não conhece o comando.
        this.problem = problem.includes("unknown variant")
          ? t("Este daemon ainda não informa as dependências: atualize-o para ver o mapa.")
          : problem;
        return;
      }
      this.problem = "";
      this.graph = response.value.DependencyGraph;
      if (!this.project(this.selected)) this.selected = "";
    },

    project(id) {
      return (this.graph?.projects || []).find((project) => project.id === id);
    },
    get selectedName() {
      return this.project(this.selected)?.name || "";
    },
    get layout() {
      return this.graph ? layoutDependencies(this.graph) : { positions: {}, links: [], isolated: [], width: 0, height: 0 };
    },
    get lines() {
      const layout = this.layout;
      return layout.links.map((link) => {
        const isStrong = link.from === this.selected || link.to === this.selected;
        const tone = !this.selected ? "" : isStrong ? " dependencies__line--strong" : " dependencies__line--faint";
        return {
          id: `${link.from}>${link.to}`,
          path: linkPath(layout, link),
          css: "dependencies__line" + tone + (link.isUsed ? "" : " dependencies__line--dashed"),
          marker: this.selected && isStrong ? "url(#dependency-arrow-strong)" : "url(#dependency-arrow)",
        };
      });
    },

    card(id) {
      const project = this.project(id);
      const running = project.services.filter((service) => service.is_running).length;
      let tone = "";
      if (this.selected) {
        const isLinked = this.layout.links.some(
          (link) => (link.from === id && link.to === this.selected) || (link.to === id && link.from === this.selected)
        );
        tone = id === this.selected ? "selected" : isLinked ? "linked" : "dimmed";
      }
      return {
        id,
        name: project.name,
        icon: project.infra_host ? "◈" : "◧",
        detail: t`${running} de ${project.services.length} no ar`,
        css: "dependencies__card" + (tone && ` dependencies__card--${tone}`),
      };
    },
    get cards() {
      return Object.entries(this.layout.positions).map(([id, position]) => ({
        ...this.card(id),
        place: `left:${position.x}px;top:${position.y}px`,
      }));
    },
    get isolated() {
      return this.layout.isolated.map((id) => this.card(id));
    },

    reason(kind) {
      if (kind === "Link") return t("vínculo");
      if (kind === "DependsOn") return t("dependência declarada");
      if (kind === "Uses") return t("usa o servidor compartilhado");
      return t("tem acesso, sem usar");
    },
    serviceName(projectId, serviceId) {
      const service = (this.project(projectId)?.services || []).find((service) => service.id === serviceId);
      return service?.name || t("o projeto");
    },
    /** As ligações do projeto escolhido, serviço por serviço. */
    relations(belongs) {
      return (this.graph?.edges || []).filter(belongs).map((edge, index) => {
        const label = (projectId, serviceId) =>
          (projectId === this.selected ? "" : (this.project(projectId)?.name || "?") + " › ") + this.serviceName(projectId, serviceId);
        return {
          id: index,
          text: `${label(edge.from_project, edge.from_service)} → ${label(edge.to_project, edge.to_service)}`,
          reason: this.reason(edge.kind),
        };
      });
    },
    get groups() {
      const id = this.selected;
      return [
        {
          title: "DEPENDE DE",
          none: "Nenhum outro projeto.",
          rows: this.relations((edge) => edge.from_project === id && edge.to_project !== id),
        },
        {
          title: "USADO POR",
          none: "Nenhum outro projeto.",
          rows: this.relations((edge) => edge.to_project === id && edge.from_project !== id),
        },
        {
          title: "DENTRO DO PROJETO",
          none: "Nenhuma ligação entre os serviços dele.",
          rows: this.relations((edge) => edge.from_project === id && edge.to_project === id),
        },
      ];
    },

    // Clicar de novo no escolhido solta a escolha.
    pick(id) {
      this.selected = this.selected === id ? "" : id;
    },
    open() {
      const project = this.project(this.selected);
      if (!project) return;
      if (project.infra_host) this.store.nav("infra");
      else this.store.openProject(project.id);
    },
  }));
});
