// service_graph.js — as dependências serviço por serviço: a árvore e o grafo da tela Dependências.
// Conta pura, a mesma da GUI (views/scripts/domain/service_graph.luau): mudou aqui, muda lá.
// Recebe o `DependencyGraph` do daemon.
export const NODE_WIDTH = 210;
export const NODE_HEIGHT = 62;
const NODE_GAP = 28;
const LAYER_GAP = 64;
const LANE_WIDTH = 16; // o corredor de uma ligação que pula uma camada
const GROUP_GAP = 56;
const PADDING = 20;
const MAX_ROW_WIDTH = 680; // cabe na janela padrão; mais largo que isso, o próximo grupo desce

const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/** Os serviços com alguma ligação e as ligações entre eles, uma por par e sentido (`from` usa `to`).
 * Um projeto que só tem acesso a um servidor entra como nó (`project:<id>`), ligado por tracejado. */
export function serviceGraph(graph) {
  const known = new Map();
  let total = 0;
  for (const project of graph.projects) {
    const base = { projectId: project.id, projectName: project.name, isInfra: project.infra_host };
    known.set(`project:${project.id}`, { ...base, id: `project:${project.id}`, name: project.name, isProject: true, isRunning: false });
    for (const service of project.services) {
      total += 1;
      known.set(service.id, { ...base, id: service.id, name: service.name, isProject: false, isRunning: service.is_running });
    }
  }
  const nodes = new Map();
  const byPair = new Map();
  for (const edge of graph.edges) {
    const from = known.get(edge.from_service || `project:${edge.from_project}`);
    const to = known.get(edge.to_service);
    if (!from || !to || from === to) continue;
    nodes.set(from.id, from).set(to.id, to);
    const pair = `${from.id}>${to.id}`;
    if (!byPair.has(pair)) byPair.set(pair, { from: from.id, to: to.id, kinds: [], isUsed: false });
    const link = byPair.get(pair);
    if (!link.kinds.includes(edge.kind)) link.kinds.push(edge.kind);
    link.isUsed ||= edge.kind !== "Access";
  }
  const key = (node) => [node.projectName.toLowerCase(), node.name.toLowerCase(), node.id];
  const order = [...nodes.values()].sort((left, right) => {
    const [a, b] = [key(left), key(right)];
    return byText(a[0], b[0]) || byText(a[1], b[1]) || byText(a[2], b[2]);
  });
  const linked = order.filter((node) => !node.isProject).length;
  return { nodes, order: order.map((node) => node.id), links: [...byPair.values()], unlinked: total - linked };
}

/** Só o que toca o projeto: os serviços dele e os vizinhos diretos. */
export function onlyProject(model, projectId) {
  const inside = (id) => model.nodes.get(id).projectId === projectId;
  const links = model.links.filter((link) => inside(link.from) || inside(link.to));
  const kept = new Set(links.flatMap((link) => [link.from, link.to]));
  return { ...model, links, order: model.order.filter((id) => kept.has(id)) };
}

function targetsOf(model) {
  const targets = new Map(model.order.map((id) => [id, []]));
  for (const link of model.links) targets.get(link.from).push(link.to);
  const place = new Map(model.order.map((id, index) => [id, index]));
  for (const list of targets.values()) list.sort((a, b) => place.get(a) - place.get(b));
  return targets;
}

// Quantas ligações há até o fim da cadeia mais comprida. Num ciclo, a que o fecharia não conta.
function levelsOf(order, targets) {
  const level = new Map();
  const visiting = new Set();
  const visit = (id) => {
    if (level.has(id)) return level.get(id);
    visiting.add(id);
    let deepest = 0;
    for (const target of targets.get(id)) {
      if (!visiting.has(target)) deepest = Math.max(deepest, visit(target) + 1);
    }
    visiting.delete(id);
    level.set(id, deepest);
    return deepest;
  };
  order.forEach(visit);
  return level;
}

function reachOf(targets, start) {
  const seen = new Set();
  const pending = [start];
  while (pending.length) {
    for (const target of targets.get(pending.pop())) {
      if (!seen.has(target)) {
        seen.add(target);
        pending.push(target);
      }
    }
  }
  return seen;
}

/** As linhas visíveis da árvore, na ordem. `toggled[id da linha]` guarda o que a pessoa abriu ou
 * fechou; sem isso, tudo nasce aberto, menos um ramo repetido. */
export function treeRows(model, projectId, toggled) {
  const targets = targetsOf(model);
  const level = levelsOf(model.order, targets);
  const reach = new Map(model.order.map((id) => [id, reachOf(targets, id)]));
  const links = new Map(model.links.map((link) => [`${link.from}>${link.to}`, link]));
  const rows = [];
  const projects = [];
  for (const id of model.order) {
    const node = model.nodes.get(id);
    if (projectId && node.projectId !== projectId) continue;
    if (projects.at(-1)?.id !== node.projectId) projects.push({ id: node.projectId, name: node.projectName, isInfra: node.isInfra, members: [] });
    projects.at(-1).members.push(id);
  }

  for (const project of projects) {
    const expanded = new Set();
    const isOpen = (id, isDefault) => toggled[id] ?? isDefault;

    const emit = (id, parent, path, depth, ancestors) => {
      const node = model.nodes.get(id);
      const isCycle = ancestors.includes(id);
      const children = isCycle ? [] : targets.get(id);
      const rowId = `${path}/${id}`;
      const open = children.length > 0 && isOpen(rowId, !expanded.has(id));
      // O mesmo serviço já está embaixo de um irmão: a ligação direta fica, com o aviso.
      const via = parent && !isCycle ? targets.get(parent).find((sibling) => sibling !== id && reach.get(sibling).has(id) && !reach.get(id).has(sibling)) : undefined;
      const link = parent && links.get(`${parent}>${id}`);
      rows.push({
        id: rowId, node: id, depth, name: node.name, isFolder: false, isInfra: false,
        projectName: node.projectId === project.id ? "" : node.projectName,
        isRunning: node.isRunning, kinds: link ? link.kinds : [], isUsed: link ? link.isUsed : true,
        hasChildren: children.length > 0, isOpen: open, isCycle, via: via ? model.nodes.get(via).name : "",
      });
      if (children.length) expanded.add(id);
      if (open) emitChildren(id, rowId, depth + 1, [...ancestors, id]);
    };
    // A cadeia mais comprida primeiro: assim se lê web → api → db.
    const emitChildren = (id, path, depth, ancestors) => {
      const children = targets.get(id).map((child, index) => ({ child, index }));
      children.sort((a, b) => level.get(b.child) - level.get(a.child) || a.index - b.index);
      for (const { child } of children) emit(child, id, path, depth, ancestors);
    };

    const members = new Set(project.members);
    const used = new Set(model.links.filter((link) => members.has(link.from) && members.has(link.to)).map((link) => link.to));
    const roots = project.members.filter((id) => !used.has(id));
    // Num ciclo todos são usados: o primeiro ainda não alcançado vira raiz.
    const covered = new Set(roots.flatMap((id) => [id, ...reach.get(id)]));
    for (const id of project.members) {
      if (covered.has(id)) continue;
      roots.push(id);
      covered.add(id);
      reach.get(id).forEach((other) => covered.add(other));
    }

    const folder = `folder:${project.id}`;
    const open = isOpen(folder, true);
    rows.push({
      id: folder, node: "", depth: 0, name: project.name, isFolder: true, isInfra: project.isInfra, projectName: "", isRunning: false,
      kinds: [], isUsed: true, hasChildren: true, isOpen: open, isCycle: false, via: "",
    });
    if (!open) continue;
    for (const id of roots) {
      // O projeto que só tem acesso não é uma linha: os servidores ficam direto na pasta.
      if (model.nodes.get(id).isProject) emitChildren(id, `${folder}/${id}`, 1, [id]);
      else emit(id, "", folder, 1, []);
    }
  }
  return rows;
}

// Os grupos de serviços ligados entre si, do maior para o menor.
function groupsOf(model) {
  const near = new Map(model.order.map((id) => [id, []]));
  for (const link of model.links) {
    near.get(link.from).push(link.to);
    near.get(link.to).push(link.from);
  }
  const groups = [];
  const seen = new Set();
  for (const start of model.order) {
    if (seen.has(start)) continue;
    const members = new Set([start]);
    const pending = [start];
    seen.add(start);
    while (pending.length) {
      for (const other of near.get(pending.pop())) {
        if (!seen.has(other)) {
          seen.add(other);
          members.add(other);
          pending.push(other);
        }
      }
    }
    groups.push(model.order.filter((id) => members.has(id)));
  }
  return groups.map((ids, index) => ({ ids, index })).sort((a, b) => b.ids.length - a.ids.length || a.index - b.index).map((group) => group.ids);
}

function crossings(layers, segments, column) {
  let count = 0;
  for (let rank = 0; rank < layers.length - 1; rank += 1) {
    const here = segments.filter((segment) => segment.rank === rank);
    for (let i = 0; i < here.length; i += 1) {
      for (let j = i + 1; j < here.length; j += 1) {
        const top = column.get(here[i].top) - column.get(here[j].top);
        const bottom = column.get(here[i].bottom) - column.get(here[j].bottom);
        if (top * bottom < 0) count += 1;
      }
    }
  }
  return count;
}

// Um grupo: camadas de cima para baixo, com um corredor em cada camada que uma ligação pula.
function layoutGroup(ids, links, level) {
  const highest = Math.max(...ids.map((id) => level.get(id)));
  const layers = Array.from({ length: highest + 1 }, () => []);
  const rankOf = new Map();
  const widthOf = new Map();
  for (const id of ids) {
    rankOf.set(id, highest - level.get(id));
    widthOf.set(id, NODE_WIDTH);
    layers[rankOf.get(id)].push(id);
  }
  const chains = [];
  const segments = [];
  links.forEach((link, index) => {
    const isBack = rankOf.get(link.from) > rankOf.get(link.to);
    const [top, bottom] = isBack ? [link.to, link.from] : [link.from, link.to];
    const chain = [top];
    for (let rank = rankOf.get(top) + 1; rank < rankOf.get(bottom); rank += 1) {
      const lane = `lane:${index}:${rank}`;
      widthOf.set(lane, LANE_WIDTH);
      layers[rank].push(lane);
      chain.push(lane);
    }
    chain.push(bottom);
    for (let step = 0; step < chain.length - 1; step += 1) {
      segments.push({ rank: rankOf.get(top) + step, top: chain[step], bottom: chain[step + 1] });
    }
    chains.push({ link, chain, isBack, rank: rankOf.get(top) });
  });

  // Cada um perto dos seus vizinhos, indo e voltando; fica a ordem com menos cruzamentos.
  const above = new Map();
  const below = new Map();
  for (const segment of segments) {
    if (!above.has(segment.bottom)) above.set(segment.bottom, []);
    if (!below.has(segment.top)) below.set(segment.top, []);
    above.get(segment.bottom).push(segment.top);
    below.get(segment.top).push(segment.bottom);
  }
  const column = new Map();
  const number = () => layers.forEach((layer) => layer.forEach((id, index) => column.set(id, index)));
  number();
  let best = layers.map((layer) => [...layer]);
  let fewest = crossings(layers, segments, column);
  for (let sweep = 0; sweep < 8 && fewest > 0; sweep += 1) {
    const isDown = sweep % 2 === 0;
    for (let step = 1; step < layers.length; step += 1) {
      const rank = isDown ? step : layers.length - 1 - step;
      const near = isDown ? above : below;
      const weight = new Map(
        layers[rank].map((id, index) => {
          const list = near.get(id) || [];
          const mean = list.length ? list.reduce((sum, other) => sum + column.get(other), 0) / list.length : index;
          return [id, mean + index / 10000];
        })
      );
      layers[rank].sort((a, b) => weight.get(a) - weight.get(b));
      layers[rank].forEach((id, index) => column.set(id, index));
    }
    const count = crossings(layers, segments, column);
    if (count < fewest) {
      fewest = count;
      best = layers.map((layer) => [...layer]);
    }
  }

  // O centro de cada um: a média dos vizinhos, sem ninguém invadir o lado.
  const center = new Map();
  for (const layer of best) {
    let x = 0;
    for (const id of layer) {
      center.set(id, x + widthOf.get(id) / 2);
      x += widthOf.get(id) + NODE_GAP;
    }
  }
  for (let sweep = 0; sweep < 10; sweep += 1) {
    for (let step = 0; step < best.length; step += 1) {
      const layer = best[sweep % 2 === 0 ? step : best.length - 1 - step];
      const wanted = layer.map((id) => {
        const list = [...(above.get(id) || []), ...(below.get(id) || [])];
        return list.length ? list.reduce((sum, other) => sum + center.get(other), 0) / list.length : center.get(id);
      });
      const apart = (index) => (widthOf.get(layer[index]) + widthOf.get(layer[index + 1])) / 2 + NODE_GAP;
      const fromLeft = [...wanted];
      for (let index = 1; index < layer.length; index += 1) fromLeft[index] = Math.max(fromLeft[index], fromLeft[index - 1] + apart(index - 1));
      const fromRight = [...wanted];
      for (let index = layer.length - 2; index >= 0; index -= 1) fromRight[index] = Math.min(fromRight[index], fromRight[index + 1] - apart(index));
      layer.forEach((id, index) => center.set(id, (fromLeft[index] + fromRight[index]) / 2));
    }
  }
  let left = Infinity;
  let right = -Infinity;
  for (const layer of best) {
    for (const id of layer) {
      left = Math.min(left, center.get(id) - widthOf.get(id) / 2);
      right = Math.max(right, center.get(id) + widthOf.get(id) / 2);
    }
  }
  return {
    ids, chains, center, rankOf, left,
    width: right - left,
    height: layers.length * NODE_HEIGHT + (layers.length - 1) * LAYER_GAP,
  };
}

// As curvas de uma ligação, da borda de quem usa à borda do usado.
function curvesOf(group, chain, x, y) {
  const points = [];
  chain.chain.forEach((id, index) => {
    const top = y + (chain.rank + index) * (NODE_HEIGHT + LAYER_GAP);
    // A volta de um ciclo sai ao lado, para não cair em cima da ida.
    const at = x + group.center.get(id) - group.left + (chain.isBack ? 24 : 0);
    if (index > 0) points.push({ x: at, y: top });
    if (index < chain.chain.length - 1) points.push({ x: at, y: top + NODE_HEIGHT });
  });
  if (chain.isBack) points.reverse();
  const curves = [];
  for (let index = 0; index < points.length - 1; index += 1) {
    const [start, finish] = [points[index], points[index + 1]];
    const middle = (start.y + finish.y) / 2;
    curves.push([start, { x: start.x, y: middle }, { x: finish.x, y: middle }, finish]);
  }
  return curves;
}

/** O grafo: o canto de cima à esquerda de cada serviço e as curvas de cada ligação. */
export function layoutServices(model) {
  const level = levelsOf(model.order, targetsOf(model));
  const groups = groupsOf(model).map((ids) => {
    const members = new Set(ids);
    return layoutGroup(ids, model.links.filter((link) => members.has(link.from)), level);
  });
  const positions = {};
  const links = [];
  const limit = Math.max(MAX_ROW_WIDTH, ...groups.map((group) => group.width));
  let [x, y, tallest, width] = [PADDING, PADDING, 0, 0];
  for (const group of groups) {
    if (x > PADDING && x + group.width > PADDING + limit) {
      x = PADDING;
      y += tallest + GROUP_GAP;
      tallest = 0;
    }
    for (const id of group.ids) {
      positions[id] = {
        x: x + group.center.get(id) - group.left - NODE_WIDTH / 2,
        y: y + group.rankOf.get(id) * (NODE_HEIGHT + LAYER_GAP),
      };
    }
    for (const chain of group.chains) links.push({ ...chain.link, curves: curvesOf(group, chain, x, y) });
    tallest = Math.max(tallest, group.height);
    width = Math.max(width, x + group.width);
    x += group.width + GROUP_GAP;
  }
  return { positions, links, width: groups.length ? width + PADDING + 24 : 0, height: groups.length ? y + tallest + PADDING : 0 };
}

export function curvesPath(curves) {
  const at = (point) => `${point.x.toFixed(1)} ${point.y.toFixed(1)}`;
  return `M${at(curves[0][0])}` + curves.map((curve) => ` C${at(curve[1])} ${at(curve[2])} ${at(curve[3])}`).join("");
}
