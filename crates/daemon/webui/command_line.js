// command_line.js — a linha de comando digitada, em partes e de volta, com as aspas do shell. A GUI tem
// o mesmo em `views/scripts/domain/command_line.luau`: mude os dois juntos.

const SPACE = /[ \t\r\n\f\v]/;

/** `node a.js 'b c'` → `["node", "a.js", "b c"]`; `null` se uma aspa abriu e não fechou. Nada de shell
 * além das aspas: `$X`, `&&` e `|` são texto comum. */
export function splitCommandLine(text) {
  const parts = [];
  let word = "";
  let started = false;
  let quote = "";
  for (let index = 0; index < text.length; index++) {
    const char = text[index];
    const following = text[index + 1] ?? "";
    const escapes = following === '"' || following === "\\";
    if (char === "\\" && following && (quote === "" || (quote === '"' && escapes))) {
      word += following;
      started = true;
      index++;
    } else if (quote) {
      if (char === quote) quote = "";
      else word += char;
    } else if (char === "'" || char === '"') {
      quote = char;
      started = true;
    } else if (SPACE.test(char)) {
      if (started) parts.push(word);
      word = "";
      started = false;
    } else {
      word += char;
      started = true;
    }
  }
  if (quote) return null;
  if (started) parts.push(word);
  return parts;
}

function quoted(part) {
  if (part && !/[ \t\r\n\f\v'"\\]/.test(part)) return part;
  if (!part.includes("'")) return `'${part}'`;
  return `"${part.replace(/[\\"]/g, "\\$&")}"`;
}

/** O inverso de `splitCommandLine`: aspas só na parte que precisa delas. */
export function joinCommandLine(parts) {
  return parts.map(quoted).join(" ");
}

/** O comando gravado no serviço (`run_command` + `run_args`) numa linha só. */
export function specCommandLine(spec) {
  return joinCommandLine([...(spec.run_command ? [spec.run_command] : []), ...(spec.run_args || [])]);
}
