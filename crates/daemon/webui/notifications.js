// notifications.js — o sininho da webui: `Alpine.store("notifications")`. Espelho de
// domain/desktop_notifications.luau da GUI, com as mesmas regras.
//
// As que nascem no navegador (deploy, git, repositório, versão nova) ficam no `localStorage`. As do
// daemon (lembretes, certificado, e-mail) são dele: chegam no snapshot, e aqui só se guarda o que já
// foi exibido. A bolinha só marca como lida; o card marca e abre a tela do assunto.
import { t } from "./i18n.js";
import { dateTimeFull } from "./format.js";

const RECORDS_KEY = "rustploy.notifications";
const SHOWN_KEY = "rustploy.notifications.shown";
const ALERTED_KEY = "rustploy.notifications.alerted";
const MAX_RECORDS = 100;
// Com mais avisos novos que isto de uma vez, sai um só, resumido.
const SUMMARY_ABOVE = 3;

function read(key, fallback) {
  try {
    return JSON.parse(localStorage.getItem(key)) ?? fallback;
  } catch {
    return fallback;
  }
}

function write(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // sem localStorage (modo privado): vale só nesta sessão
  }
}

/** "26/12/2027 09:00", na hora deste navegador. */
export function momentLabel(isoTimestamp) {
  return isoTimestamp ? dateTimeFull(isoTimestamp).slice(0, 16) : "";
}

function serverItem(notification) {
  const due = notification.due_at ? t`Vence em ${momentLabel(notification.due_at)}.` : "";
  return {
    id: notification.id,
    title: notification.title,
    body: [due, notification.body].filter(Boolean).join(" "),
    at: Date.parse(notification.created_at) || 0,
    destination:
      notification.source === "email" && notification.source_id === "check"
        ? { view: "settings", tab: "email" }
        : { view: "notifications" },
  };
}

export function registerNotifications(Alpine) {
  Alpine.store("notifications", {
    isOpen: false,
    records: read(RECORDS_KEY, []),
    serverItems: [],
    serverCount: 0,
    permission: "Notification" in window ? Notification.permission : "unsupported",

    get app() {
      return Alpine.store("app");
    },

    /** As não lidas, daqui e do daemon, da mais nova para a mais antiga. */
    get unread() {
      return [...this.records.filter((record) => !record.read), ...this.serverItems].sort((left, right) => right.at - left.at);
    },

    get unreadCount() {
      return this.records.filter((record) => !record.read).length + this.serverCount;
    },

    save() {
      write(RECORDS_KEY, this.records);
    },

    /** Grava uma notificação nova. `false` = este id já existia. */
    add(id, title, body, destination) {
      // Outra aba pode ter gravado desde então.
      this.records = read(RECORDS_KEY, this.records);
      if (this.records.some((record) => record.id === id)) return false;
      this.records = [{ id, title, body, destination, at: Date.now(), read: false }, ...this.records].slice(0, MAX_RECORDS);
      this.save();
      return true;
    },

    /** `add`, e também um aviso do navegador. */
    alert(id, title, body, destination) {
      if (this.add(id, title, body, destination)) this.show(id, title, body);
    },

    // ── Aviso do navegador ─────────────────────────────────────────────

    /** Por que os avisos do navegador não saem, ou "" se saem. */
    get browserProblem() {
      if (!window.isSecureContext) return t("O navegador só mostra avisos em páginas HTTPS.");
      if (this.permission === "unsupported") return t("Este navegador não mostra avisos.");
      if (this.permission === "denied") return t("Os avisos estão bloqueados nas permissões deste site.");
      return "";
    },

    get canEnableBrowser() {
      return window.isSecureContext && this.permission === "default";
    },

    async enableBrowser() {
      this.permission = await Notification.requestPermission();
    },

    /** O `tag` faz o navegador trocar o aviso repetido, em vez de empilhar um por aba aberta. */
    async show(id, title, body) {
      if (this.permission !== "granted") return;
      const options = { body, tag: id, icon: "/icons/icon-192.png", data: { id } };
      try {
        const registration = await navigator.serviceWorker?.getRegistration();
        if (registration) await registration.showNotification(title, options);
        else {
          const shown = new Notification(title, options);
          shown.onclick = () => {
            window.focus();
            this.openItem(id);
          };
        }
      } catch {
        // no celular `new Notification` é recusado sem service worker: fica o sininho
      }
    },

    // ── Ler e abrir ────────────────────────────────────────────────────

    /** A bolinha: marca como lida, sem abrir nada. */
    async markRead(id) {
      if (this.records.some((record) => record.id === id)) {
        this.records = this.records.map((record) => (record.id === id ? { ...record, read: true } : record));
        this.save();
        return;
      }
      if (!this.serverItems.some((item) => item.id === id)) return;
      await this.changeServer(
        { NotificationMarkRead: { ids: [id] } },
        this.serverItems.filter((item) => item.id !== id),
        this.serverCount - 1
      );
    },

    async markAllRead() {
      this.records = this.records.map((record) => ({ ...record, read: true }));
      this.save();
      if (this.serverCount > 0) await this.changeServer("NotificationMarkAllRead", [], 0);
    },

    /** Somem na hora e voltam se o daemon recusar. */
    async changeServer(command, items, count) {
      const before = [this.serverItems, this.serverCount];
      this.serverItems = items;
      this.serverCount = count;
      const response = await this.app.api.rpcChecked(command);
      if (!response.ok) {
        [this.serverItems, this.serverCount] = before;
        this.app.toastError(response.error);
      }
    },

    /** O card: abre a tela do assunto e marca como lida. */
    openItem(id) {
      const item = this.unread.find((candidate) => candidate.id === id);
      if (!item) return;
      this.isOpen = false;
      const { view, tab, serviceId, jobId } = item.destination || {};
      if (serviceId) this.app.openService(serviceId);
      else if (jobId) this.app.openJob(jobId);
      else if (tab === "gitsync") this.app.stateGitOpen();
      else if (view) {
        this.app.nav(view);
        if (tab) this.app.settingsTab = tab;
      }
      this.markRead(id);
    },

    openAll() {
      this.isOpen = false;
      this.app.nav("notifications");
    },

    // ── De onde vêm ────────────────────────────────────────────────────

    /** As não lidas do daemon, a cada snapshot. Um daemon antigo não manda a seção. */
    trackServer(inbox) {
      if (!inbox) return;
      const items = inbox.unread.map(serverItem);
      const shown = read(SHOWN_KEY, {});
      const fresh = items.filter((item) => !shown[item.id]);
      // Só quem ainda está no snapshot continua lembrado; com a lista cortada, quem ficou de fora pode voltar.
      const kept = inbox.unread_count > items.length ? { ...shown } : {};
      for (const item of items) kept[item.id] = true;
      write(SHOWN_KEY, kept);
      this.serverItems = items;
      this.serverCount = Math.max(inbox.unread_count, items.length);
      if (fresh.length > SUMMARY_ABOVE) {
        this.announce("summary", "Rustploy", t`Você tem ${fresh.length} avisos novos.`);
        return;
      }
      for (const item of fresh.reverse()) this.announce(item.id, item.title, item.body);
    },

    /** Aviso do navegador ou, sem a permissão dele, um toast. */
    announce(id, title, body) {
      if (this.permission === "granted") return this.show(id, title, body);
      this.app.toastWarn(body ? `${title}: ${body}` : title);
    },

    /** Ao desconectar: as do daemon são de quem tem o token. */
    forgetServer() {
      this.isOpen = false;
      this.serverItems = [];
      this.serverCount = 0;
    },

    /** O começo e o fim de todo deploy, inclusive o de um webhook ou de outra pessoa. */
    trackDeploy(event, serviceName) {
      const destination = { serviceId: event.service_id };
      if (event.state === "Live") {
        this.alert(`${event.deployment_id}:finished`, t("Deploy concluído"), t`${serviceName} está no ar e recebendo tráfego.`, destination);
      } else if (event.state === "Failed") {
        this.alert(`${event.deployment_id}:finished`, t("Deploy falhou"), `${serviceName}: ${event.message || event.state}`, destination);
      } else if (!["Pruning", "Stopped", "Draining", "RollingBack"].includes(event.state)) {
        this.alert(`${event.deployment_id}:started`, t("Deploy iniciado"), t`Deploy iniciado para ${serviceName}.`, destination);
      }
    },

    /** O problema da sincronização ("" = nenhum): avisa quando começa, e de novo se voltar. */
    trackGitProblem(problem) {
      const alerted = read(ALERTED_KEY, {});
      // Uma contagem que muda ("3 valores em claro") não é um problema novo.
      const kind = problem.replace(/\b\d+\b/g, "#");
      if (kind === (alerted.git || "")) return;
      write(ALERTED_KEY, { ...alerted, git: kind });
      if (kind) this.alert(`git:${Date.now()}`, t("Sincronização com Git"), problem, { view: "settings", tab: "gitsync" });
    },

    /** Repositórios que o próximo deploy não vai conseguir clonar: um aviso por serviço ou job. */
    trackRepoProblems(repoRefs, reasonOf) {
      const alerted = read(ALERTED_KEY, {});
      const repos = { ...alerted.repos };
      let changed = false;
      for (const repoRef of repoRefs) {
        const isBroken = repoRef.health === "Broken";
        // Sem resposta do provedor o problema continua como estava.
        const isSettled = !isBroken && repoRef.status !== "Unavailable";
        if (isBroken && !repos[repoRef.id]) {
          repos[repoRef.id] = true;
          changed = true;
          const destination = repoRef.is_job ? { jobId: repoRef.id } : { serviceId: repoRef.id };
          this.alert(`repo:${repoRef.id}:${Date.now()}`, t("Repositório inacessível"), `${repoRef.name}: ${reasonOf(repoRef)}`, destination);
        } else if (isSettled && repos[repoRef.id]) {
          delete repos[repoRef.id];
          changed = true;
        }
      }
      if (changed) write(ALERTED_KEY, { ...read(ALERTED_KEY, {}), repos });
    },

    /** Uma versão nova do Rustploy: um aviso por versão. */
    trackUpdate(version) {
      const alerted = read(ALERTED_KEY, {});
      if (alerted.update === version) return;
      write(ALERTED_KEY, { ...alerted, update: version });
      this.alert(`update:${version}`, t("Nova versão disponível"), t`O Rustploy ${version} já pode ser instalado.`, {
        view: "settings",
        tab: "updates",
      });
    },
  });

  // O clique num aviso mostrado pelo service worker chega por mensagem (ver sw.js).
  navigator.serviceWorker?.addEventListener("message", (event) => {
    if (event.data?.notificationId) Alpine.store("notifications").openItem(event.data.notificationId);
  });
}
