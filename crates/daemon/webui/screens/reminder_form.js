// screens/reminder_form.js — o formulário de um lembrete, dentro da tela "Notificações". As datas dos
// avisos e o e-mail vêm do daemon (`ReminderPreview`), com a mesma função que dispara. Porta de
// views/home/notifications/reminder_form/ da GUI.
import { momentLabel } from "../notifications.js";
import { t } from "../i18n.js";

const DAY = 24 * 60 * 60 * 1000;
const pad = (value) => String(value).padStart(2, "0");
const dayOf = (date) => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
const clockOf = (date) => `${pad(date.getHours())}:${pad(date.getMinutes())}`;

/** O dia de hoje daqui a `months` meses (31/01 + 1 mês = o último dia de fevereiro). */
export function dayInMonths(months) {
  const today = new Date();
  const target = new Date(today.getFullYear(), today.getMonth() + months, 1);
  const lastDay = new Date(target.getFullYear(), target.getMonth() + 1, 0).getDate();
  target.setDate(Math.min(today.getDate(), lastDay));
  return dayOf(target);
}

/** Dia e hora deste navegador com o fuso junto: "2027-12-26T09:00:00-03:00". */
export function localTimestamp(day, clock) {
  const date = new Date(`${day}T${clock}:00`);
  if (Number.isNaN(date.getTime())) return null;
  const offset = -date.getTimezoneOffset();
  const size = Math.abs(offset);
  return `${day}T${clock}:00${offset < 0 ? "-" : "+"}${pad(Math.floor(size / 60))}:${pad(size % 60)}`;
}

export function advanceLabel({ amount, unit }) {
  if (amount === 0) return t("na hora");
  const isOne = amount === 1;
  if (unit === "hours") return isOne ? t("1 hora antes") : t`${amount} horas antes`;
  if (unit === "days") return isOne ? t("1 dia antes") : t`${amount} dias antes`;
  if (unit === "weeks") return isOne ? t("1 semana antes") : t`${amount} semanas antes`;
  return isOne ? t("1 mês antes") : t`${amount} meses antes`;
}

function emptyForm() {
  return {
    title: "",
    description: "",
    dueDay: dayInMonths(12),
    dueClock: "09:00",
    savedDueAt: "",
    isRecurring: false,
    everyMonths: 12,
    advances: [
      { amount: 1, unit: "months" },
      { amount: 7, unit: "days" },
      { amount: 0, unit: "hours" },
    ],
    recipientIds: [],
    templateId: "",
    link: "",
    variables: [],
    isActive: true,
  };
}

document.addEventListener("alpine:init", () => {
  // Montado por um `x-if` a cada abertura; `reminderId` é o id, ou "new".
  Alpine.data("reminderForm", (reminderId, close) => ({
    get store() {
      return Alpine.store("app");
    },
    form: emptyForm(),
    newAdvance: { amount: 15, unit: "days" },
    advanceDay: "",
    newVariable: { name: "", value: "" },
    recipients: [],
    templates: [],
    isEmailReady: false,
    alerts: [],
    problem: "",
    email: null,
    isEmailShown: false,
    failure: "",
    advanceLabel,

    async init() {
      const [reminders, email, templates] = await Promise.all([
        reminderId === "new" ? null : this.store.api.rpc("ReminderList"),
        this.store.api.rpc("EmailSettingsGet"),
        this.store.api.rpc("NotificationTemplateList"),
      ]);
      const view = email.value?.EmailSettings;
      this.recipients = view?.recipients || [];
      this.isEmailReady = !!view?.settings && view.settings.enabled !== false && this.recipients.length > 0;
      this.templates = templates.value?.NotificationTemplates || [];
      if (reminderId !== "new") {
        const found = (reminders.value?.Reminders || []).find((row) => row.reminder.id === reminderId);
        if (found) this.fill(found.reminder);
        else this.failure = reminders.error || t("Este lembrete não existe mais.");
      }
      this.advanceDay = this.form.dueDay;
      await this.preview();
      // O que muda as datas ou o e-mail refaz a conferência; digitar o título, não.
      const { form } = this;
      this.$watch(
        () => [form.dueDay, form.dueClock, form.isRecurring, form.everyMonths, form.templateId].join("|"),
        () => this.preview()
      );
    },

    fill(reminder) {
      const due = new Date(reminder.due_at);
      Object.assign(this.form, {
        title: reminder.title,
        description: reminder.description || "",
        dueDay: dayOf(due),
        dueClock: clockOf(due),
        savedDueAt: reminder.due_at,
        isRecurring: !!reminder.every_months,
        everyMonths: reminder.every_months || 12,
        advances: reminder.advances,
        recipientIds: reminder.recipient_ids || [],
        templateId: reminder.template_id || "",
        link: reminder.link || "",
        variables: Object.entries(reminder.variables || {}).map(([name, value]) => ({ name, value })),
        isActive: reminder.enabled !== false,
      });
    },

    input() {
      const form = this.form;
      let dueAt = localTimestamp(form.dueDay, form.dueClock);
      if (!dueAt) return null;
      // A data não mudou: vai como estava, com o fuso de quem cadastrou.
      if (form.savedDueAt && Date.parse(form.savedDueAt) === Date.parse(dueAt)) dueAt = form.savedDueAt;
      return {
        title: form.title.trim(),
        description: form.description.trim(),
        due_at: dueAt,
        every_months: form.isRecurring ? Number(form.everyMonths) || 0 : null,
        advances: form.advances,
        recipient_ids: form.recipientIds,
        template_id: form.templateId || null,
        link: form.link.trim(),
        variables: Object.fromEntries(form.variables.map(({ name, value }) => [name, value])),
        enabled: form.isActive,
      };
    },

    /** Pergunta ao daemon quando os avisos saem e como fica o e-mail. */
    async preview() {
      const input = this.input();
      if (!input) return;
      const response = await this.store.api.rpc({ ReminderPreview: { reminder: { ...input, title: input.title || "…" } } });
      const preview = response.value?.ReminderPreview;
      this.alerts = preview?.upcoming_alerts || [];
      this.email = preview || null;
      if (!preview) {
        this.problem = response.error || "";
      } else if (preview.missing_variables.length) {
        this.problem = t`O modelo pede variáveis sem valor: ${preview.missing_variables.join(", ")}`;
        if (!this.newVariable.name) this.newVariable.name = preview.missing_variables[0];
      } else {
        this.problem = this.alerts.length ? "" : t("Nenhum aviso pela frente nessa data.");
      }
    },

    get alertsLabel() {
      return this.alerts.map(momentLabel).join(" · ");
    },

    dueIn(months) {
      this.form.dueDay = dayInMonths(months);
    },

    pushAdvance(amount, unit) {
      if (this.form.advances.some((advance) => advance.amount === amount && advance.unit === unit)) return;
      this.form.advances = [...this.form.advances, { amount, unit }];
      return this.preview();
    },
    addAdvance() {
      const amount = Math.floor(Number(this.newAdvance.amount));
      if (amount >= 0) return this.pushAdvance(amount, this.newAdvance.unit);
    },
    /** O dia escolhido vira "tantos dias antes", para valer também quando o lembrete repete. */
    addAdvanceDay() {
      const days = Math.round((Date.parse(this.form.dueDay) - Date.parse(this.advanceDay)) / DAY);
      if (!(days >= 0)) {
        this.store.toastWarn(t("Escolha um dia antes do vencimento."));
        return;
      }
      return this.pushAdvance(days, "days");
    },
    removeAdvance(index) {
      this.form.advances = this.form.advances.filter((_, position) => position !== index);
      return this.preview();
    },

    addVariable() {
      const name = this.newVariable.name.trim();
      if (!name) return;
      const others = this.form.variables.filter((variable) => variable.name !== name);
      this.form.variables = [...others, { name, value: this.newVariable.value.trim() }];
      this.newVariable = { name: "", value: "" };
      return this.preview();
    },
    removeVariable(name) {
      this.form.variables = this.form.variables.filter((variable) => variable.name !== name);
      return this.preview();
    },

    async showEmail() {
      await this.preview();
      this.isEmailShown = true;
    },

    cancel() {
      close();
    },
    async save() {
      const reminder = this.input();
      if (!reminder) {
        this.failure = t("Escolha a data do vencimento.");
        return;
      }
      const command = reminderId === "new" ? { ReminderCreate: { reminder } } : { ReminderUpdate: { id: reminderId, reminder } };
      const response = await this.store.api.rpcChecked(command);
      if (!response.ok) {
        this.failure = response.error;
        return response;
      }
      this.store.toastOk(t("Lembrete salvo"));
      close();
      return response;
    },
  }));
});
