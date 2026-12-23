// dependency_layout.js — onde fica cada projeto no mapa de dependências, e por onde passam as
// linhas. Conta pura, a mesma da GUI (views/scripts/domain/dependency_layout.luau): mudou aqui,
// muda lá. À esquerda, os projetos de que os outros precisam; cada projeto fica uma coluna à
// direita do último de que depende.
export const CARD_WIDTH = 210;
export const CARD_HEIGHT = 62;
const COLUMN_GAP = 120;
const ROW_GAP = 22;
const PADDING = 20;

/** As ligações entre projetos diferentes, uma por par e sentido: `from` depende de `to`.
 * `isUsed` é falso quando `from` só tem acesso, sem usar. */
export function projectLinks(edges) {
  const byPair = new Map();
  for (const edge of edges) {
    if (edge.from_project === edge.to_project) continue;
    const pair = `${edge.from_project}>${edge.to_project}`;
    if (!byPair.has(pair)) byPair.set(pair, { from: edge.from_project, to: edge.to_project, isUsed: false });
    byPair.get(pair).isUsed ||= edge.kind !== "Access";
  }
  return [...byPair.values()];
}

// A coluna de cada projeto. Num ciclo, a ligação que o fecharia é ignorada na conta (e desenhada
// do mesmo jeito).
function columnOf(ids, links) {
  const needs = new Map(ids.map((id) => [id, links.filter((link) => link.from === id).map((link) => link.to)]));
  const level = new Map();
  const visiting = new Set();
  const visit = (id) => {
    if (level.has(id)) return level.get(id);
    visiting.add(id);
    let deepest = 0;
    for (const target of needs.get(id) || []) {
      if (!visiting.has(target)) deepest = Math.max(deepest, visit(target) + 1);
    }
    visiting.delete(id);
    level.set(id, deepest);
    return deepest;
  };
  ids.forEach(visit);
  return level;
}

// Cada projeto perto dos de que depende: menos linhas se cruzam. O desempate mantém a ordem
// alfabética.
function sortColumns(columns, links) {
  const row = new Map();
  for (const column of columns) {
    const weight = new Map(
      column.map((id, index) => {
        const near = links.filter((link) => link.from === id && row.has(link.to)).map((link) => row.get(link.to));
        const mean = near.length ? near.reduce((sum, value) => sum + value, 0) / near.length : 0;
        return [id, mean + (index + 1) / 1000];
      })
    );
    column.sort((left, right) => weight.get(left) - weight.get(right));
    column.forEach((id, index) => row.set(id, (index + 1) / column.length));
  }
}

export function layoutDependencies(graph) {
  const links = projectLinks(graph.edges);
  const linked = new Set(links.flatMap((link) => [link.from, link.to]));
  const projects = [...graph.projects].sort(
    (left, right) => left.name.toLowerCase().localeCompare(right.name.toLowerCase()) || (left.id < right.id ? -1 : 1)
  );
  const ids = projects.filter((project) => linked.has(project.id)).map((project) => project.id);
  const isolated = projects.filter((project) => !linked.has(project.id)).map((project) => project.id);

  const level = columnOf(ids, links);
  const columns = [];
  for (const id of ids) {
    while (columns.length <= level.get(id)) columns.push([]);
    columns[level.get(id)].push(id);
  }
  sortColumns(columns, links);

  const tallest = Math.max(0, ...columns.map((column) => column.length));
  const step = CARD_HEIGHT + ROW_GAP;
  const positions = {};
  columns.forEach((column, index) => {
    const offset = ((tallest - column.length) * step) / 2;
    column.forEach((id, row) => {
      positions[id] = { x: PADDING + index * (CARD_WIDTH + COLUMN_GAP), y: PADDING + offset + row * step };
    });
  });
  return {
    columns,
    positions,
    links,
    isolated,
    width: columns.length ? 2 * PADDING + columns.length * CARD_WIDTH + (columns.length - 1) * COLUMN_GAP : 0,
    height: tallest ? 2 * PADDING + tallest * step - ROW_GAP : 0,
  };
}

/** O `d` do traço de uma ligação, do projeto que depende ao usado. Uma ligação que volta (ciclo)
 * sai pelo outro lado e mais embaixo, para não cair em cima da ida. */
export function linkPath(layout, link) {
  const from = layout.positions[link.from];
  const to = layout.positions[link.to];
  if (!from || !to) return "";
  const isBack = from.x <= to.x;
  const middle = CARD_HEIGHT / 2 + (isBack ? 14 : 0);
  const side = isBack ? 1 : -1;
  const start = { x: from.x + (isBack ? CARD_WIDTH : 0), y: from.y + middle };
  const finish = { x: to.x + (isBack ? 0 : CARD_WIDTH), y: to.y + middle };
  const bend = Math.max(40, Math.abs(start.x - finish.x) / 2);
  return `M${start.x} ${start.y} C${start.x + side * bend} ${start.y} ${finish.x - side * bend} ${finish.y} ${finish.x} ${finish.y}`;
}
