// screens/email_settings.js — Settings → E-mail: o servidor SMTP, os destinatários, o teste automático e
// os modelos. A senha nunca volta do daemon: em branco, vale a gravada. Porta de
// views/home/settings/email/ da GUI.
import { momentLabel } from "../notifications.js";
import { dayInMonths, localTimestamp } from "./reminder_form.js";
import { currentLanguage, t } from "../i18n.js";

// A porta de sempre de cada segurança: escolher uma troca a outra.
const PORTS = { starttls: 587, tls: 465, none: 25 };
const SYSTEM_VARIABLES = [
  "title", "description", "link", "due_date", "due_time", "days_left", "days_left_text", "server_name",
];

function emptyServer() {
  return {
    enabled: true,
    host: "",
    port: PORTS.starttls,
    security: "starttls",
    username: "",
    password: "",
    from_address: "",
    from_name: "Rustploy",
    language: currentLanguage(),
    // O fuso deste navegador, para "às 08:00" ser 08:00 aqui.
    check: { enabled: true, every_days: 1, clock: "08:00", offset: localTimestamp(dayInMonths(0), "08:00").slice(19), send_message: false },
  };
}

document.addEventListener("alpine:init", () => {
  Alpine.data("emailSettings", () => ({
    get store() {
      return Alpine.store("app");
    },
    server: emptyServer(),
    view: { recipients: [] }, // a resposta de EmailSettingsGet
    failure: "",
    progress: "",
    newRecipient: { name: "", address: "" },
    templates: [],
    template: null, // o modelo aberto no editor
    templatePreview: null,

    init() {
      this.$watch(() => this.store.settingsTab, (tab) => {
        if (tab === "email") this.load();
      });
    },

    async load() {
      const [email, templates] = await Promise.all([
        this.store.api.rpc("EmailSettingsGet"),
        this.store.api.rpc("NotificationTemplateList"),
      ]);
      this.failure = email.ok ? "" : email.error;
      if (email.ok) this.apply(email.value?.EmailSettings);
      this.templates = templates.value?.NotificationTemplates || [];
    },

    apply(view) {
      if (!view) return;
      this.view = view;
      const server = { ...emptyServer(), ...view.settings, password: "" };
      const check = view.settings?.check;
      if (check) server.check = { ...check, clock: check.at.slice(0, 5), offset: check.at.slice(5) };
      this.server = server;
    },

    get isConfigured() {
      return !!this.view.settings;
    },
    get checkFailed() {
      return !!this.view.last_check && !this.view.last_check.succeeded;
    },
    get checkLabel() {
      const last = this.view.last_check;
      let text = t("Ainda não testado.");
      if (last?.succeeded) text = t`Último teste: ${momentLabel(last.at)}, funcionou`;
      else if (last) text = t`Último teste: ${momentLabel(last.at)}: ${last.message || ""}`;
      return this.view.next_check_at ? text + t` · próximo: ${momentLabel(this.view.next_check_at)}` : text;
    },

    pickSecurity(security) {
      if (Object.values(PORTS).includes(Number(this.server.port))) this.server.port = PORTS[security];
      this.server.security = security;
    },

    settings() {
      const { password, check, ...server } = this.server;
      const { clock, offset, ...rest } = check;
      return {
        ...server,
        host: server.host.trim(),
        port: Number(server.port) || 0,
        username: server.username.trim(),
        from_address: server.from_address.trim(),
        password: password || null,
        check: { ...rest, every_days: Number(check.every_days) || 0, at: clock + offset },
      };
    },

    async save() {
      this.failure = "";
      const response = await this.store.api.rpcChecked({ EmailSettingsSet: { settings: this.settings() } });
      if (response.ok) {
        this.progress = "";
        this.apply(response.value?.EmailSettings);
      } else this.failure = response.error;
      this.store.toastResult(response, t("Servidor de e-mail salvo"));
      return response;
    },

    /** Com o que está na tela, sem gravar. Vai para o primeiro destinatário; sem nenhum, só faz login. */
    async tryConnection() {
      this.failure = "";
      this.progress = t("testando…");
      const first = this.view.recipients[0];
      const response = await this.store.api.rpcChecked({
        EmailSettingsTest: { settings: this.settings(), recipient_id: first?.id || null },
      });
      this.progress = "";
      if (!response.ok) this.failure = response.error;
      else {
        this.progress = first
          ? t`E-mail de teste enviado para ${first.address}`
          : t("Login aceito. Falta um destinatário para testar o envio.");
      }
      this.store.toastResult(response, t("O servidor de e-mail respondeu bem"));
      return response;
    },

    async checkNow() {
      const response = await this.store.api.rpcChecked({ EmailSettingsTest: {} });
      this.store.toastResult(response, t("O servidor de e-mail respondeu bem"));
      const email = await this.store.api.rpc("EmailSettingsGet");
      // Só o resultado do teste: o que está digitado no formulário fica.
      if (email.ok) this.view = email.value?.EmailSettings || this.view;
      return response;
    },

    async clear() {
      const detail = t("Os lembretes passam a avisar só no app. Os destinatários e os modelos continuam.");
      if (!confirm(t("Remover o servidor de e-mail?") + "\n\n" + detail)) return;
      return this.change("EmailSettingsClear", t("Servidor de e-mail removido"));
    },

    /** Muda algo no daemon e relê a aba. */
    async change(command, message) {
      const response = await this.store.api.rpcChecked(command);
      this.store.toastResult(response, message);
      if (response.ok) await this.load();
      return response;
    },

    // ── Destinatários ──────────────────────────────────────────────────

    async addRecipient() {
      const address = this.newRecipient.address.trim();
      const recipient = { id: "", name: this.newRecipient.name.trim() || address, address };
      const response = await this.store.api.rpcChecked({ EmailRecipientSave: { recipient } });
      this.store.toastResult(response, t("Destinatário salvo"));
      if (response.ok) {
        this.newRecipient = { name: "", address: "" };
        await this.reloadRecipients();
      }
      return response;
    },
    async removeRecipient(recipient) {
      if (!confirm(t`Remover o destinatário ${recipient.address}?`)) return;
      const response = await this.store.api.rpcChecked({ EmailRecipientDelete: { id: recipient.id } });
      this.store.toastResult(response, t("Destinatário removido"));
      if (response.ok) await this.reloadRecipients();
      return response;
    },
    // Só a lista: o formulário do servidor pode estar pela metade.
    async reloadRecipients() {
      const email = await this.store.api.rpc("EmailSettingsGet");
      if (email.ok) this.view = email.value?.EmailSettings || this.view;
    },
    async sendTest(recipient) {
      const response = await this.store.api.rpcChecked({ EmailSettingsTest: { recipient_id: recipient.id } });
      this.store.toastResult(response, t`E-mail de teste enviado para ${recipient.address}`);
      return response;
    },

    // ── Modelos ────────────────────────────────────────────────────────

    editTemplate(template) {
      this.templatePreview = null;
      this.template = template
        ? { ...template }
        : { id: "", name: "", subject: "{{title}}: {{days_left_text}}", body: "{{description}}" };
    },
    /** A prévia usa um lembrete de exemplo; cada variável própria aparece com o próprio nome. */
    async previewTemplate() {
      const template = { ...this.template, name: this.template.name.trim() || "…" };
      const names = [...(template.subject + " " + template.body).matchAll(/\{\{\s*([^\s{}]+)\s*\}\}/g)].map((match) => match[1]);
      const own = names.filter((name) => !SYSTEM_VARIABLES.includes(name));
      const reminder = {
        title: t("Renovar a VPS"),
        description: t("Pagar pelo painel do provedor."),
        due_at: localTimestamp(dayInMonths(1), "09:00"),
        advances: [{ amount: 0, unit: "hours" }],
        variables: Object.fromEntries(own.map((name) => [name, `[${name}]`])),
      };
      const response = await this.store.api.rpcChecked({ ReminderPreview: { reminder, template } });
      if (response.ok) this.templatePreview = response.value?.ReminderPreview || null;
      else this.store.toastError(response.error);
      return response;
    },
    async saveTemplate() {
      const response = await this.store.api.rpcChecked({ NotificationTemplateSave: { template: this.template } });
      this.store.toastResult(response, t("Modelo salvo"));
      if (response.ok) {
        this.template = null;
        await this.reloadTemplates();
      }
      return response;
    },
    async removeTemplate(template) {
      if (!confirm(t`Remover o modelo ${template.name}?`)) return;
      const response = await this.store.api.rpcChecked({ NotificationTemplateDelete: { id: template.id } });
      this.store.toastResult(response, t("Modelo removido"));
      if (response.ok) await this.reloadTemplates();
      return response;
    },
    async reloadTemplates() {
      const templates = await this.store.api.rpc("NotificationTemplateList");
      if (templates.ok) this.templates = templates.value?.NotificationTemplates || [];
    },
  }));
});
