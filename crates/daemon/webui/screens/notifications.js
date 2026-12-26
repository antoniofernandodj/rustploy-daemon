// screens/notifications.js — tela "Notificações": a caixa de entrada do daemon (com a situação de cada
// e-mail) e a lista de lembretes. O formulário está em reminder_form.js. Porta de
// views/home/notifications/ da GUI.
import { momentLabel } from "../notifications.js";
import { t } from "../i18n.js";

const PAGE = 50;
const DAY = 24 * 60 * 60 * 1000;

/** Quantos dias de calendário faltam, na data deste navegador. */
function daysUntil(isoTimestamp) {
  const midnight = (date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  return Math.round((midnight(new Date(isoTimestamp)) - midnight(new Date())) / DAY);
}

export function timeLeft(isoTimestamp) {
  const days = daysUntil(isoTimestamp);
  if (Date.parse(isoTimestamp) < Date.now()) {
    if (days === 0) return t("venceu hoje");
    return days === -1 ? t("venceu ontem") : t`venceu há ${-days} dias`;
  }
  if (days === 0) return t("vence hoje");
  return days === 1 ? t("vence amanhã") : t`faltam ${days} dias`;
}

export function repeatsLabel(everyMonths) {
  if (!everyMonths) return "";
  if (everyMonths === 12) return t("todo ano");
  return everyMonths === 1 ? t("todo mês") : t`a cada ${everyMonths} meses`;
}

function deliveryLabel(delivery) {
  const problem = delivery.last_error || "";
  if (delivery.status === "sent") return t`${delivery.recipient}: enviado`;
  if (delivery.status === "canceled") return t`${delivery.recipient}: cancelado`;
  if (delivery.status === "failed") return t`${delivery.recipient}: falhou: ${problem}`;
  if (problem) return t`${delivery.recipient}: tentando de novo às ${momentLabel(delivery.next_attempt_at)} (${problem})`;
  return t`${delivery.recipient}: na fila`;
}

document.addEventListener("alpine:init", () => {
  Alpine.data("notificationsScreen", () => ({
    get store() {
      return Alpine.store("app");
    },
    tab: "inbox",
    editing: "", // o id do lembrete no formulário, "new", ou "" (a lista)
    notifications: [],
    hasMore: false,
    unreadOnly: false,
    reminders: [],
    failure: "",

    init() {
      this.$watch(() => this.store.view, (view) => {
        if (view !== "notifications") return;
        this.tab = "inbox";
        this.editing = "";
        this.load();
      });
      // Chegou, foi lida ou reenviada em outro lugar: o snapshot traz a seção nova.
      this.$watch(() => JSON.stringify(this.store.snap?.notifications || null), () => {
        if (this.store.view === "notifications" && !this.editing) this.load();
      });
    },

    pickTab(tab) {
      this.tab = tab;
      this.editing = "";
      return this.load();
    },

    load() {
      return this.tab === "inbox" ? this.loadInbox() : this.loadReminders();
    },

    async loadInbox(before = null) {
      const limit = before ? PAGE : Math.min(Math.max(this.notifications.length, PAGE), 200);
      const [response, reminders] = await Promise.all([
        this.store.api.rpc({ NotificationList: { unread_only: this.unreadOnly, before, limit } }),
        this.store.api.rpc("ReminderList"),
      ]);
      if (reminders.ok) this.reminders = reminders.value?.Reminders || [];
      this.failure = response.ok ? "" : response.error;
      if (!response.ok) return;
      const page = response.value?.Notifications || [];
      this.notifications = before ? [...this.notifications, ...page] : page;
      this.hasMore = page.length === limit;
    },

    loadMore() {
      return this.loadInbox(this.notifications.at(-1)?.id);
    },

    async loadReminders() {
      const response = await this.store.api.rpc("ReminderList");
      this.failure = response.ok ? "" : response.error;
      if (response.ok) this.reminders = response.value?.Reminders || [];
    },

    /** "Resolvido" vale enquanto este vencimento estiver em aberto, lida ou não. */
    isOpenDue(reminderId, dueAt) {
      const view = this.reminders.find((candidate) => candidate.reminder.id === reminderId);
      const openDue = view && (view.overdue_at || view.next_due_at);
      return !!openDue && Date.parse(openDue) === Date.parse(dueAt);
    },

    get inboxRows() {
      return this.notifications.map((notification) => ({
        id: notification.id,
        title: notification.title,
        body: notification.body,
        at: momentLabel(notification.created_at),
        due: notification.due_at ? t`Vence em ${momentLabel(notification.due_at)}` : "",
        link: notification.link || "",
        isRead: !!notification.read_at,
        severity: notification.severity,
        deliveries: (notification.deliveries || []).map(deliveryLabel),
        canRetry: (notification.deliveries || []).some((delivery) => delivery.status === "failed"),
        canHandle: notification.source === "reminder" && this.isOpenDue(notification.source_id, notification.due_at),
        reminderId: notification.source_id,
        dueAt: notification.due_at,
      }));
    },

    get reminderRows() {
      return this.reminders.map(({ reminder, next_due_at, overdue_at, upcoming_alerts }) => {
        const openDue = overdue_at || next_due_at;
        let alert = t("nenhum aviso pela frente");
        if (reminder.enabled === false) alert = t("desligado");
        else if (upcoming_alerts[0]) alert = t`próximo aviso em ${momentLabel(upcoming_alerts[0])}`;
        let tone = "muted";
        if (overdue_at) tone = "error";
        else if (openDue && reminder.enabled !== false) tone = daysUntil(openDue) <= 7 ? "warn" : "ok";
        return {
          id: reminder.id,
          title: reminder.title,
          left: openDue ? timeLeft(openDue) : t("resolvido"),
          tone,
          repeats: repeatsLabel(reminder.every_months),
          detail: t`Vence em ${momentLabel(openDue || reminder.due_at)} · ${alert}`,
          openDue,
        };
      });
    },

    // ── Ações ──────────────────────────────────────────────────────────

    async change(command, message) {
      const response = await this.store.api.rpcChecked(command);
      if (message || !response.ok) this.store.toastResult(response, message);
      if (response.ok) await this.load();
      return response;
    },

    markRead(id) {
      return this.change({ NotificationMarkRead: { ids: [id] } });
    },
    markAllRead() {
      return this.change("NotificationMarkAllRead");
    },
    sendAgain(id) {
      return this.change({ NotificationEmailRetry: { id } }, t("O e-mail voltou para a fila"));
    },
    async markHandled(id, dueAt) {
      const question = t("Marcar como resolvido?");
      const detail = t`Os avisos que faltavam para ${momentLabel(dueAt)} não saem mais. Se o lembrete repete, passa a valer o próximo vencimento.`;
      if (!confirm(question + "\n\n" + detail)) return;
      return this.change({ ReminderMarkHandled: { id, due_at: dueAt } }, t("Marcado como resolvido"));
    },
    async saveCalendar(id) {
      const response = await this.store.api.rpcChecked({ ReminderCalendar: { id } });
      const calendar = response.value?.ReminderCalendar;
      if (response.ok && calendar) this.store.downloadTextFile(calendar.filename, calendar.content, "text/calendar");
      else this.store.toastError(response.error);
      return response;
    },
    async removeReminder(id, title) {
      if (!confirm(t`Remover o lembrete "${title}"? Ele não avisa mais.`)) return;
      return this.change({ ReminderDelete: { id } }, t("Lembrete removido"));
    },
  }));
});
