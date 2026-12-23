// repo_picker.js — escolher um repositório digitando: o campo filtra os repositórios da conta
// conectada, e só vale o que se escolhe na lista. A mesma caixa em serviços, jobs e na
// sincronização do estado (na GUI, o `autocomplete`). Uso:
//
//   <div x-data="repoPicker(() => repos, () => repoEscolhido, (fullName) => escolher(fullName))"></div>
import { t } from "./i18n.js";

const LIMIT = 50;

/** Os repositórios cujo nome tem todas as palavras digitadas. */
export function filterRepos(repos, typed) {
  const words = String(typed || "").toLowerCase().split(/\s+/).filter(Boolean);
  return (repos || []).filter((repo) => {
    const name = repo.full_name.toLowerCase();
    return words.every((word) => name.includes(word));
  });
}

const MARKUP = `
  <input class="field__input u-mono" type="text" role="combobox" autocomplete="off" spellcheck="false"
         aria-autocomplete="list" :aria-expanded="isOpen" :placeholder="placeholder"
         x-model="typed" @focus="open($event)" @input="isOpen = true; isFiltering = true; highlighted = 0"
         @keydown.arrow-down.prevent="move(1)" @keydown.arrow-up.prevent="move(-1)"
         @keydown.enter.prevent="choose(matches[highlighted])" @keydown.escape.stop="close()" @blur="close()" />
  <column class="repo-picker__list" role="listbox" x-show="isOpen && repos().length">
    <template x-for="(repo, index) in matches" :key="repo.full_name">
      <button type="button" role="option" class="repo-picker__option" tabindex="-1"
              :class="index === highlighted && 'repo-picker__option--active'" :aria-selected="repo.full_name === chosen()"
              @mousedown.prevent="choose(repo)" x-text="repo.full_name"></button>
    </template>
    <text class="u-muted repo-picker__note" x-show="!matches.length" x-text="nothingFound"></text>
  </column>`;

export function registerRepoPicker(Alpine) {
  Alpine.data("repoPicker", (repos, chosen, pick) => ({
    typed: "",
    isOpen: false,
    // Ao abrir com um já escolhido, a lista vem inteira; só filtra depois de digitar.
    isFiltering: false,
    highlighted: 0,
    repos: () => repos() || [],
    chosen,

    init() {
      this.$el.classList.add("repo-picker");
      this.$el.innerHTML = MARKUP;
      this.$watch(() => chosen(), (name) => {
        this.typed = name || "";
      });
      this.typed = chosen() || "";
    },

    get placeholder() {
      return t("digite para filtrar os repositórios");
    },
    get nothingFound() {
      return t("Nenhum repositório com esse nome.");
    },
    get matches() {
      return filterRepos(this.repos(), this.isFiltering ? this.typed : "").slice(0, LIMIT);
    },

    open(event) {
      this.isOpen = true;
      this.isFiltering = false;
      this.highlighted = 0;
      event.target.select();
    },
    move(delta) {
      this.isOpen = true;
      const count = this.matches.length;
      if (count) this.highlighted = (this.highlighted + delta + count) % count;
      this.$nextTick(() => this.$el.closest(".repo-picker")?.querySelector(".repo-picker__option--active")?.scrollIntoView({ block: "nearest" }));
    },
    choose(repo) {
      if (!this.isOpen || !repo) return;
      this.typed = repo.full_name;
      this.isOpen = false;
      if (repo.full_name !== chosen()) pick(repo.full_name);
    },
    // Texto que não virou escolha volta ao repositório que está valendo.
    close() {
      this.isOpen = false;
      this.typed = chosen() || "";
    },
  }));
}
