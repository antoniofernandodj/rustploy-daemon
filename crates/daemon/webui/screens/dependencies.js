// screens/dependencies.js — quem depende de quem (na GUI, o mini-app "Dependências"), em três
// exibições: a plana (um cartão por projeto, ../dependency_layout.js), a árvore e o grafo (os
// serviços, ../service_graph.js). Os dados vêm do daemon (`DependencyGraph`). As linhas são um SVG
// atrás dos cartões, que são botões de verdade.
import { layoutDependencies, linkPath } from "../dependency_layout.js";
import { curvesPath, layoutServices, onlyProject, serviceGraph, treeRows } from "../service_graph.js";
import { t } from "../i18n.js";

document.addEventListener("alpine:init", () => {
  Alpine.data("dependencies", () => ({
    graph: null,
    display: "flat", // "flat" | "tree" | "graph"
    selected: "", // o projeto escolhido na plana; nas outras duas, o filtro
    service: "", // o serviço escolhido na árvore ou no grafo
    toggled: {}, // os ramos da árvore que a pessoa abriu ou fechou, pelo id da linha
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
      if (!this.model.nodes.has(this.service)) this.service = "";
    },

    project(id) {
      return (this.graph?.projects || []).find((project) => project.id === id);
    },
    get isFlat() {
      return this.display === "flat";
    },
    get model() {
      return serviceGraph(this.graph || { projects: [], edges: [] });
    },
    get selectedName() {
      return (this.isFlat ? this.project(this.selected) : this.model.nodes.get(this.service))?.name || "";
    },
    get selectedDetail() {
      const node = this.isFlat ? null : this.model.nodes.get(this.service);
      return node ? this.nodeDetail(node) : "";
    },
    get layout() {
      if (!this.graph || this.display === "tree") return { positions: {}, links: [], isolated: [], width: 0, height: 0 };
      if (this.isFlat) return layoutDependencies(this.graph);
      const model = this.model;
      return { isolated: [], ...layoutServices(this.selected ? onlyProject(model, this.selected) : model) };
    },
    /** O cartão em destaque. Um serviço que o filtro deixou de fora não apaga os outros. */
    highlighted(layout) {
      const id = this.isFlat ? this.selected : this.service;
      return this.isFlat || layout.positions[id] ? id : "";
    },
    get lines() {
      const layout = this.layout;
      const chosen = this.highlighted(layout);
      return layout.links.map((link) => {
        const isStrong = link.from === chosen || link.to === chosen;
        const tone = !chosen ? "" : isStrong ? " dependencies__line--strong" : " dependencies__line--faint";
        return {
          id: `${link.from}>${link.to}`,
          path: link.curves ? curvesPath(link.curves) : linkPath(layout, link),
          css: "dependencies__line" + tone + (link.isUsed ? "" : " dependencies__line--dashed"),
          marker: chosen && isStrong ? "url(#dependency-arrow-strong)" : "url(#dependency-arrow)",
        };
      });
    },

    nodeDetail(node) {
      if (node.isProject) return t("projeto");
      return `${node.projectName} · ${node.isRunning ? t("no ar") : t("parado")}`;
    },
    nodeIcon(node) {
      if (node.isProject) return "◧";
      return node.isInfra ? "◈" : "▣";
    },
    card(id, layout, model) {
      const chosen = this.highlighted(layout);
      let tone = "";
      if (chosen) {
        const isLinked = layout.links.some((link) => (link.from === id && link.to === chosen) || (link.to === id && link.from === chosen));
        tone = id === chosen ? "selected" : isLinked ? "linked" : "dimmed";
      }
      const css = "dependencies__card" + (tone && ` dependencies__card--${tone}`);
      if (!this.isFlat) {
        const node = model.nodes.get(id);
        return { id, name: node.name, icon: this.nodeIcon(node), detail: this.nodeDetail(node), isChosen: id === chosen, css };
      }
      const project = this.project(id);
      const running = project.services.filter((service) => service.is_running).length;
      return {
        id,
        name: project.name,
        icon: project.infra_host ? "◈" : "◧",
        detail: t`${running} de ${project.services.length} no ar`,
        isChosen: id === chosen,
        css,
      };
    },
    get cards() {
      const [layout, model] = [this.layout, this.model];
      return Object.entries(layout.positions).map(([id, position]) => ({
        ...this.card(id, layout, model),
        place: `left:${position.x}px;top:${position.y}px`,
      }));
    },
    get isolated() {
      const [layout, model] = [this.layout, this.model];
      return layout.isolated.map((id) => this.card(id, layout, model));
    },
    get unlinked() {
      const count = this.isFlat ? 0 : this.model.unlinked;
      return count ? t`Serviços sem nenhuma ligação, fora do desenho: ${count}.` : "";
    },
    /** As linhas da árvore: as pastas dos projetos e, em cada uma, do serviço que ninguém usa até o
     * mais usado. */
    get branches() {
      if (this.display !== "tree") return [];
      const model = this.model;
      return treeRows(model, this.selected, this.toggled).map((row) => {
        const notes = [row.projectName, row.kinds.map((kind) => this.reason(kind)).join(" + ")];
        if (row.via) notes.push(t`também via ${row.via}`);
        if (row.isCycle) notes.push(t("ciclo: já está acima"));
        const isChosen = !!row.node && row.node === this.service;
        return {
          ...row,
          detail: notes.filter(Boolean).join(" · "),
          icon: row.isFolder ? (row.isInfra ? "◈" : "◧") : this.nodeIcon(model.nodes.get(row.node)),
          dot: row.isFolder ? "" : row.isRunning ? "dependencies__dot dependencies__dot--ok" : "dependencies__dot",
          isChosen,
          css: "dependencies__branch-label" + (isChosen ? " dependencies__branch-label--selected" : ""),
        };
      });
    },
    toggleBranch(row) {
      this.toggled[row.id] = !row.isOpen;
    },
    // A pasta abre e fecha; o serviço é escolhido.
    pickBranch(row) {
      if (row.isFolder) this.toggleBranch(row);
      else this.pick(row.node);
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
    /** As ligações do serviço escolhido. */
    serviceRelations(belongs) {
      const model = this.model;
      const own = model.nodes.get(this.service);
      const label = (id) => {
        const node = model.nodes.get(id);
        return node.isProject || node.projectId === own.projectId ? node.name : `${node.projectName} › ${node.name}`;
      };
      return (own ? model.links.filter(belongs) : []).map((link, index) => ({
        id: index,
        text: `${label(link.from)} → ${label(link.to)}`,
        reason: link.kinds.map((kind) => this.reason(kind)).join(" + "),
      }));
    },
    get groups() {
      if (!this.isFlat) {
        return [
          { title: "DEPENDE DE", none: "Nenhum serviço.", rows: this.serviceRelations((link) => link.from === this.service) },
          { title: "USADO POR", none: "Nenhum serviço.", rows: this.serviceRelations((link) => link.to === this.service) },
        ];
      }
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
      if (this.isFlat) this.selected = this.selected === id ? "" : id;
      else this.service = this.service === id ? "" : id;
    },
    open() {
      const node = this.isFlat ? null : this.model.nodes.get(this.service);
      if (node && !node.isProject) {
        this.store.selectedProjectId = node.projectId;
        this.store.openService(node.id);
        return;
      }
      const project = this.project(node ? node.projectId : this.selected);
      if (!project) return;
      if (project.infra_host) this.store.nav("infra");
      else this.store.openProject(project.id);
    },
  }));
});
