// screens/schedules.js — tela "Schedules": jobs one-shot (docker-compose)
// agendados ou manuais, de todos os projetos. Porta da seção
// `equals="schedules"` de home.gv. O wizard "novo job" e o modal de logs ao
// vivo moraram pro store (app.js) — a mesma aba "Jobs" do projeto
// (screens/project_detail.js) abre o mesmo wizard, então o estado não podia
// ficar preso a este componente. Este módulo só formata a tabela.
import { jobSummaryRows, jobRunRows, timeHms } from "../format.js";

document.addEventListener("alpine:init", () => {
  Alpine.data("schedules", () => ({
    get store() {
      return Alpine.store("app");
    },
    timeHms,

    get rows() {
      return jobSummaryRows(this.store.snap?.jobs, this.store.search, this.store.jobsInflight)
        .sort((left, right) => `${left.project}\u0000${left.name}`.localeCompare(`${right.project}\u0000${right.name}`));
    },
  }));

  // Tela de um job (view "job").
  Alpine.data("jobDetail", () => ({
    get store() {
      return Alpine.store("app");
    },
    get job() {
      return this.store.jobsById[this.store.selectedJobId] || null;
    },
    get row() {
      const list = (this.store.snap?.jobs || []).filter((item) => item.job.id === this.store.selectedJobId);
      return jobSummaryRows(list, "", this.store.jobsInflight)[0] || null;
    },
    get runs() {
      return jobRunRows(this.store.jobRuns);
    },
  }));
});
